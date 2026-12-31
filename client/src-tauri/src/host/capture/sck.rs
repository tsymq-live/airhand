use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use airhand_proto::session::CursorShape;
use anyhow::{Context, Result, anyhow, bail};
use objc2::rc::{Retained, autoreleasepool};
use objc2_core_foundation::CFRetained;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::kCGDisplayStreamYCbCrMatrix_ITU_R_709_2;
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGDisplayIsAsleep, CGImageAlphaInfo,
    CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPixelFormatType,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_screen_capture_kit::{
    SCCaptureDynamicRange, SCFrameStatus, SCStreamConfiguration, SCStreamOutputType,
};

use super::{CaptureUpdate, Capturer, Frame, FramePool};
use crate::host::macos::{self, Display};
use crate::host::sck::{self, Sample};
use crate::host::{power, virtual_display};

const LAYOUT_CHECK: Duration = Duration::from_secs(2);
const STATE_CHECK: Duration = Duration::from_millis(500);
const CURSOR_POLL: Duration = Duration::from_millis(50);
const QUEUE_DEPTH: isize = 4;

#[derive(Clone)]
pub struct GpuFrame {
    source: u64,
    buffer: CFRetained<CVPixelBuffer>,
}

unsafe impl Send for GpuFrame {}
unsafe impl Sync for GpuFrame {}

/// 只借用锁定期间的平面。Y 和 UV 各有自己的行距，行末的填充不是画面的一部分。
#[derive(Clone, Copy)]
pub(crate) struct Nv12<'a> {
    pub y: (&'a [u8], usize),
    pub uv: (&'a [u8], usize),
}

impl Nv12<'_> {
    pub(crate) fn read_rgb(
        self,
        size: (u32, u32),
        out: &mut [u8],
        scratch: &mut Vec<u8>,
    ) -> Result<()> {
        super::nv12_to_color(size, self.y, self.uv, scratch, out, true)
    }
}

struct ReadLock<'a>(&'a CVPixelBuffer);

impl Drop for ReadLock<'_> {
    fn drop(&mut self) {
        unsafe { CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::ReadOnly) };
    }
}

impl GpuFrame {
    #[cfg(test)]
    pub(crate) fn synthetic(buffer: CFRetained<CVPixelBuffer>) -> Self {
        Self { source: 1, buffer }
    }

    /// 采集的编号（见 [`super::next_source`]）
    pub fn source(&self) -> u64 {
        self.source
    }

    pub fn pixel_buffer(&self) -> &CVPixelBuffer {
        &self.buffer
    }

    pub fn size(&self) -> (u32, u32) {
        (
            CVPixelBufferGetWidth(&self.buffer) as u32,
            CVPixelBufferGetHeight(&self.buffer) as u32,
        )
    }

    /// 转成 BGRA 读进内存（软件编码时用）
    pub(super) fn read_pixels(&self, out: &mut [u8]) -> Result<()> {
        thread_local! {
            static SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
        }
        self.with_nv12(|p| SCRATCH.with(|s| super::nv12_to_color(self.size(), p.y, p.uv, &mut s.borrow_mut(), out, false)))
    }

    pub(crate) fn with_nv12<T>(&self, read: impl FnOnce(Nv12<'_>) -> Result<T>) -> Result<T> {
        let pb = &*self.buffer;
        let ro = CVPixelBufferLockFlags::ReadOnly;
        if unsafe { CVPixelBufferLockBaseAddress(pb, ro) } != 0 {
            bail!("can't lock the frame");
        }
        let _lock = ReadLock(pb);
        let (w, h) = self.size();
        let plane = |i: usize| -> Result<_> {
            let p = CVPixelBufferGetBaseAddressOfPlane(pb, i) as *const u8;
            let stride = CVPixelBufferGetBytesPerRowOfPlane(pb, i);
            let rows = CVPixelBufferGetHeightOfPlane(pb, i);
            if p.is_null()
                || stride < w as usize
                || rows < (h as usize >> i)
                || rows == 0
                || stride > isize::MAX as usize / rows
            {
                bail!("unexpected NV12 plane layout");
            }
            // SCK supplies an immutable, retained bi-planar buffer. The
            // closure can't return a borrow that outlives the read lock.
            Ok((
                unsafe { std::slice::from_raw_parts(p, stride * rows) },
                stride,
            ))
        };
        read(Nv12 {
            y: plane(0)?,
            uv: plane(1)?,
        })
    }
}

#[derive(Default)]
struct Inbox {
    st: Mutex<InboxState>,
    cv: Condvar,
}

#[derive(Default)]
struct InboxState {
    sample: Option<Sample>,
    stopped: Option<String>,
}

pub struct SckCapturer {
    index: u8,
    display: Display,
    source: u64,
    config: Retained<SCStreamConfiguration>,
    stream: sck::Stream,
    inbox: Arc<Inbox>,
    fps: u8,
    max_short: u16,
    first: bool,
    cursor: CursorReader,
    layout_checked: Instant,
    locked: Option<bool>,
    state_checked: Instant,
    shows_cursor: bool,
    covers: u64,
    vd_mode: Option<u64>,
}

fn frame_interval(fps: u8) -> CMTime {
    unsafe { CMTime::new(1, fps.max(1) as i32) }
}

impl SckCapturer {
    pub fn open(index: u8, fps: u8, max_short: u16, shows_cursor: bool) -> Result<Self> {
        macos::check_screen_permission()?;
        let display = match macos::display(index) {
            Ok(d) if !CGDisplayIsAsleep(d.id) => d,
            Ok(_) => {
                power::wake_display();
                bail!("the display is asleep");
            }
            Err(e) => {
                power::wake_display();
                return Err(e);
            }
        };
        let locked = macos::screen_locked();
        let covers = virtual_display::cover_generation();
        let vd_mode =
            virtual_display::pixels(display.id).map(|_| virtual_display::mode_generation());
        let target = sck::shareable_display(display.id, &virtual_display::cover_windows())?;
        let (w, h) = crate::host::encoder::target_size(display.width, display.height, max_short);
        let config = unsafe {
            let c = SCStreamConfiguration::new();
            c.setWidth(w as usize);
            c.setHeight(h as usize);
            c.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
            c.setColorMatrix(kCGDisplayStreamYCbCrMatrix_ITU_R_709_2);
            c.setQueueDepth(QUEUE_DEPTH);
            if objc2::available!(macos = 14.0) {
                c.setPreservesAspectRatio(false);
            }
            if objc2::available!(macos = 15.0) {
                c.setCaptureDynamicRange(SCCaptureDynamicRange::SDR);
            }
            c.setColorSpaceName(kCGColorSpaceSRGB);
            c.setShowsCursor(shows_cursor);
            c.setMinimumFrameInterval(frame_interval(fps));
            c
        };
        let inbox = Arc::new(Inbox::default());
        let (rx, stop) = (inbox.clone(), inbox.clone());
        let stream = sck::Stream::start(
            &target,
            &config,
            &[SCStreamOutputType::Screen],
            "app.airhandplus.capture",
            move |sb, kind| {
                if kind != SCStreamOutputType::Screen
                    || sck::frame_status(sb) != Some(SCFrameStatus::Complete.0)
                {
                    return;
                }
                let mut st = rx.st.lock().unwrap_or_else(|e| e.into_inner());
                st.sample = Some(Sample::retain(sb));
                rx.cv.notify_all();
            },
            move |e| {
                let mut st = stop.st.lock().unwrap_or_else(|e| e.into_inner());
                st.stopped = Some(e);
                stop.cv.notify_all();
            },
        )?;
        let d = &display;
        tracing::info!(
            screen = index,
            id = d.id,
            w = d.width,
            h = d.height,
            scale = d.scale(),
            output_w = w,
            output_h = h,
            ?locked,
            "ScreenCaptureKit capture opened"
        );
        Ok(Self {
            index,
            display,
            source: super::next_source(),
            config,
            stream,
            inbox,
            fps,
            max_short,
            first: true,
            cursor: CursorReader::default(),
            layout_checked: Instant::now(),
            locked,
            state_checked: Instant::now(),
            shows_cursor,
            covers,
            vd_mode,
        })
    }

    fn frame(&self, sb: &CMSampleBuffer) -> Result<Arc<Frame>> {
        let pb = unsafe { sb.image_buffer() }.ok_or_else(|| anyhow!("the frame has no image"))?;
        if CVPixelBufferGetPixelFormatType(&pb) != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange {
            bail!("unexpected pixel format from ScreenCaptureKit");
        }
        let gpu = GpuFrame {
            source: self.source,
            buffer: pb,
        };
        let (w, h) = gpu.size();
        let mut frame = Frame::empty(w, h);
        if let Some(t) = macos::instant_from_host_time(unsafe { sb.presentation_time_stamp() }) {
            frame.captured = t;
        }
        frame.gpu = Some(gpu);
        Ok(Arc::new(frame))
    }
}

impl Capturer for SckCapturer {
    fn next(
        &mut self,
        timeout: Duration,
        _pool: &mut FramePool,
        _draw: bool,
    ) -> Result<CaptureUpdate> {
        if virtual_display::cover_generation() != self.covers {
            bail!("the privacy mode's black windows changed");
        }
        if self
            .vd_mode
            .is_some_and(|g| g != virtual_display::mode_generation())
        {
            bail!("the virtual display's mode changed");
        }
        if self.layout_checked.elapsed() > LAYOUT_CHECK {
            self.layout_checked = Instant::now();
            if macos::display(self.index).ok().as_ref() != Some(&self.display) {
                bail!("the display layout or resolution changed");
            }
        }
        if self.state_checked.elapsed() > STATE_CHECK {
            self.state_checked = Instant::now();
            if CGDisplayIsAsleep(self.display.id) {
                bail!("the display went to sleep");
            }
            let locked = macos::screen_locked();
            if locked != self.locked {
                bail!(
                    "the screen was {}",
                    if locked == Some(true) {
                        "locked"
                    } else {
                        "unlocked"
                    }
                );
            }
        }
        let mut update = CaptureUpdate::default();
        if let Some(shape) = self.cursor.poll(self.display.scale()) {
            update.cursor_shape = Some(shape);
        }
        if self.first {
            update.cursor_visibility = Some(super::CursorVisibility::Shown);
        }
        let sample = {
            let st = self.inbox.st.lock().unwrap_or_else(|e| e.into_inner());
            let (mut st, _) = self
                .inbox
                .cv
                .wait_timeout_while(st, timeout.min(CURSOR_POLL * 2), |s| {
                    s.sample.is_none() && s.stopped.is_none()
                })
                .unwrap_or_else(|e| e.into_inner());
            if let Some(e) = st.stopped.take() {
                bail!("the system stopped the capture ({e})");
            }
            st.sample.take()
        };
        if let Some(s) = sample {
            let frame = self.frame(&s.0).context("reading the frame")?;
            if self.shows_cursor {
                update.drawn = Some(frame.clone());
            }
            update.frame = Some(frame);
            self.first = false;
        }
        Ok(update)
    }

    fn set_fps(&mut self, fps: u8) {
        if fps != self.fps {
            self.fps = fps;
            unsafe { self.config.setMinimumFrameInterval(frame_interval(fps)) };
            self.stream.update(&self.config);
        }
    }

    fn set_max_short(&mut self, max_short: u16) {
        if max_short == self.max_short {
            return;
        }
        let prev = crate::host::encoder::target_size(
            self.display.width,
            self.display.height,
            self.max_short,
        );
        self.max_short = max_short;
        let next =
            crate::host::encoder::target_size(self.display.width, self.display.height, max_short);
        if next != prev {
            unsafe {
                self.config.setWidth(next.0 as usize);
                self.config.setHeight(next.1 as usize);
            }
            self.stream.update(&self.config);
        }
    }

    fn set_shows_cursor(&mut self, shows_cursor: bool) {
        if shows_cursor != self.shows_cursor {
            self.shows_cursor = shows_cursor;
            unsafe { self.config.setShowsCursor(shows_cursor) };
            self.stream.update(&self.config);
        }
    }
}

#[cfg(not(test))]
unsafe extern "C" {
    fn ah_run_on_main_async(
        f: unsafe extern "C" fn(*mut std::ffi::c_void),
        ctx: *mut std::ffi::c_void,
    );
}

#[cfg(not(test))]
#[derive(Default)]
struct CursorReaderState {
    in_flight: std::sync::atomic::AtomicBool,
    shape: Mutex<Option<CursorShape>>,
}

#[cfg(not(test))]
unsafe extern "C" fn poll_cursor_on_main(ctx: *mut std::ffi::c_void) {
    struct ResetInFlight(Arc<CursorReaderState>);
    impl Drop for ResetInFlight {
        fn drop(&mut self) {
            self.0
                .in_flight
                .store(false, std::sync::atomic::Ordering::Release);
        }
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        let (state, scale) = *unsafe { Box::from_raw(ctx.cast::<(Arc<CursorReaderState>, f64)>()) };
        let reset = ResetInFlight(state);
        if let Some(shape) = autoreleasepool(|_| current_cursor(scale)) {
            *reset.0.shape.lock().unwrap_or_else(|e| e.into_inner()) = Some(shape);
        }
    }));
}

#[derive(Default)]
struct CursorReader {
    checked: Option<Instant>,
    last: u64,
    #[cfg(not(test))]
    state: Arc<CursorReaderState>,
}

impl CursorReader {
    fn poll(&mut self, scale: f64) -> Option<CursorShape> {
        #[cfg(not(test))]
        {
            if self.checked.is_none_or(|t| t.elapsed() >= CURSOR_POLL)
                && self
                    .state
                    .in_flight
                    .compare_exchange(
                        false,
                        true,
                        std::sync::atomic::Ordering::AcqRel,
                        std::sync::atomic::Ordering::Acquire,
                    )
                    .is_ok()
            {
                self.checked = Some(Instant::now());
                let ctx = Box::into_raw(Box::new((self.state.clone(), scale)));
                unsafe { ah_run_on_main_async(poll_cursor_on_main, ctx.cast()) };
            }
            let shape = self
                .state
                .shape
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()?;
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (
                shape.width,
                shape.height,
                shape.hot_x,
                shape.hot_y,
                &shape.rgba,
            )
                .hash(&mut h);
            let h = h.finish();
            (h != self.last).then(|| {
                self.last = h;
                shape
            })
        }
        #[cfg(test)]
        {
            if self.checked.is_some_and(|t| t.elapsed() < CURSOR_POLL) {
                return None;
            }
            self.checked = Some(Instant::now());
            let shape = autoreleasepool(|_| current_cursor(scale))?;
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (
                shape.width,
                shape.height,
                shape.hot_x,
                shape.hot_y,
                &shape.rgba,
            )
                .hash(&mut h);
            let h = h.finish();
            (h != self.last).then(|| {
                self.last = h;
                shape
            })
        }
    }
}

fn current_cursor(scale: f64) -> Option<CursorShape> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    #[allow(deprecated)]
    let cursor = objc2_app_kit::NSCursor::currentSystemCursor()?;
    let image = cursor.image();
    let hot = cursor.hotSpot();
    let size = image.size();
    if !size.width.is_finite()
        || !size.height.is_finite()
        || size.width <= 0.0
        || size.height <= 0.0
    {
        return None;
    }
    let wf = size.width * scale;
    let hf = size.height * scale;
    if !wf.is_finite() || !hf.is_finite() || wf <= 0.0 || hf <= 0.0 || wf > 256.0 || hf > 256.0 {
        return None;
    }
    let w = wf.round() as usize;
    let h = hf.round() as usize;
    if w == 0 || h == 0 || w > 256 || h > 256 {
        return None;
    }
    let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w as f64, h as f64));
    let cg = unsafe { image.CGImageForProposedRect_context_hints(&mut rect, None, None) }?;
    let mut rgba = vec![0u8; w * h * 4];
    {
        let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
        let ctx = unsafe {
            CGBitmapContextCreate(
                rgba.as_mut_ptr().cast(),
                w,
                h,
                8,
                w * 4,
                Some(&space),
                CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0,
            )
        }?;
        let r = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w as f64, h as f64));
        CGContext::draw_image(Some(&ctx), r, Some(&cg));
    }
    unpremultiply(&mut rgba);
    Some(CursorShape {
        width: w as u16,
        height: h as u16,
        hot_x: if hot.x.is_finite() {
            ((hot.x * scale).round().max(0.0) as usize).min(w - 1) as u16
        } else {
            0
        },
        hot_y: if hot.y.is_finite() {
            ((hot.y * scale).round().max(0.0) as usize).min(h - 1) as u16
        } else {
            0
        },
        rgba,
    })
}

fn unpremultiply(rgba: &mut [u8]) {
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpremultiplies() {
        let mut px = [255, 0, 0, 255, 0x80, 0x80, 0x80, 0x80, 0, 0, 0, 0];
        unpremultiply(&mut px);
        assert_eq!(px, [255, 0, 0, 255, 255, 255, 255, 128, 0, 0, 0, 0]);
    }

    #[test]
    fn reads_cursor() {
        let Some(c) = current_cursor(2.0) else {
            println!("没有读到光标（没有图形会话？）");
            return;
        };
        println!(
            "光标 {}x{}，热点 ({}, {})",
            c.width, c.height, c.hot_x, c.hot_y
        );
        assert_eq!(c.rgba.len(), c.width as usize * c.height as usize * 4);
        assert!(c.hot_x < c.width && c.hot_y < c.height);
        assert!(
            c.rgba.as_chunks::<4>().0.iter().any(|p| p[3] == 255),
            "光标是全透明的"
        );
        let mut r = CursorReader::default();
        assert!(r.poll(2.0).is_some());
        r.checked = None;
        assert!(r.poll(2.0).is_none(), "形状没变时不应重复返回");
    }

    #[test]
    #[ignore]
    fn sck_capture() {
        if !sck::require_permission() {
            return;
        }
        for max_short in [0, 720] {
            let mut cap = SckCapturer::open(0, 30, max_short, false).expect("打开采集");
            let mut pool = FramePool::default();
            let started = Instant::now();
            let frame = loop {
                assert!(started.elapsed() < Duration::from_secs(5), "没有收到画面");
                if let Some(f) = cap
                    .next(Duration::from_millis(100), &mut pool, false)
                    .unwrap()
                    .frame
                {
                    break f;
                }
            };
            let d = &cap.display;
            let size = crate::host::encoder::target_size(d.width, d.height, max_short);
            assert_eq!((frame.width, frame.height), size);
            assert_eq!(frame.gpu.as_ref().expect("画面应当在 GPU 上").size(), size);
            assert!(frame.captured.elapsed() < Duration::from_millis(500));
            let pixels = frame.pixels().unwrap();
            assert_eq!(pixels.len(), (size.0 * size.1 * 4) as usize);
            assert!(pixels.iter().any(|&b| b != 0));
            cap.set_fps(10);
        }
    }

    #[test]
    #[ignore]
    fn gamma_is_not_captured() {
        use objc2_core_graphics::{
            CGDisplayRestoreColorSyncSettings, CGError, CGSetDisplayTransferByTable,
        };
        if !sck::require_permission() {
            return;
        }
        let id = macos::display(0).expect("没有显示器").id;
        let brightness = || {
            let mut cap = SckCapturer::open(0, 30, 360, false).expect("打开采集");
            let mut pool = FramePool::default();
            let started = Instant::now();
            let frame = loop {
                assert!(started.elapsed() < Duration::from_secs(5), "没有收到画面");
                if let Some(f) = cap
                    .next(Duration::from_millis(100), &mut pool, false)
                    .unwrap()
                    .frame
                {
                    break f;
                }
            };
            let px = frame.pixels().unwrap().as_chunks::<4>().0;
            px.iter()
                .map(|p| p[0] as f64 + p[1] as f64 + p[2] as f64)
                .sum::<f64>()
                / px.len() as f64
        };
        let before = brightness();
        let zeros = [0.0f32; 256];
        let r = unsafe {
            CGSetDisplayTransferByTable(id, 256, zeros.as_ptr(), zeros.as_ptr(), zeros.as_ptr())
        };
        std::thread::sleep(Duration::from_millis(300));
        let during = brightness();
        CGDisplayRestoreColorSyncSettings();
        println!("采集到的平均亮度：调黑前 {before:.1}，调黑时 {during:.1}");
        assert_eq!(r, CGError::Success);
        assert!(
            (during - before).abs() <= before * 0.2 + 3.0,
            "调黑之后采集到的画面变了"
        );
    }
}
