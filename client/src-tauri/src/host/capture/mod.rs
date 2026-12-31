#[cfg(windows)]
mod dxgi;
#[cfg(windows)]
pub(crate) mod window;
#[cfg_attr(not(windows), allow(dead_code))]
mod overlay;
#[cfg(target_os = "macos")]
mod sck;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
mod wlr;
#[cfg(target_os = "linux")]
mod x11;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use airhand_proto::session::{CursorShape, CursorVisibility, DisplayInfo};
use anyhow::{Result, anyhow};
use tracing::{info, warn};

use super::pace::Pacer;

#[cfg(windows)]
pub use dxgi::{D3dSource, GpuFrame, ignore_gpu_preference};
#[cfg(windows)]
pub(crate) use dxgi::{Rotation, adapter1_luid, create_device, hardware_adapters};
#[cfg(target_os = "macos")]
pub use sck::GpuFrame;
#[cfg(target_os = "macos")]
pub(crate) use sck::Nv12;

#[cfg(not(any(windows, target_os = "macos")))]
#[derive(Clone)]
pub enum GpuFrame {}

#[cfg(not(any(windows, target_os = "macos")))]
impl GpuFrame {
    pub fn source(&self) -> u64 {
        match *self {}
    }

    fn read_pixels(&self, _: &mut [u8]) -> Result<()> {
        match *self {}
    }
}

#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) fn next_source() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub captured: Instant,
    pub gpu: Option<GpuFrame>,
    pixels: OnceLock<Vec<u8>>,
    spare: Mutex<Vec<u8>>,
}

impl Frame {
    pub fn from_pixels(width: u32, height: u32, data: Vec<u8>, captured: Instant) -> Self {
        assert_eq!(data.len(), width as usize * height as usize * 4);
        Self {
            width,
            height,
            captured,
            gpu: None,
            pixels: OnceLock::from(data),
            spare: Mutex::default(),
        }
    }

    fn empty(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            captured: Instant::now(),
            gpu: None,
            pixels: OnceLock::new(),
            spare: Mutex::default(),
        }
    }

    fn len(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    #[doc(hidden)]
    pub fn uncached(&self) -> Self {
        let mut f = Self::empty(self.width, self.height);
        f.captured = self.captured;
        f.gpu = self.gpu.clone();
        if f.gpu.is_none()
            && let Some(p) = self.pixels.get()
        {
            let _ = f.pixels.set(p.clone());
        }
        f
    }

    pub fn pixels(&self) -> Result<&[u8]> {
        if let Some(p) = self.pixels.get() {
            return Ok(p);
        }
        let gpu = self
            .gpu
            .as_ref()
            .ok_or_else(|| anyhow!("the frame has no pixels"))?;
        let mut spare = self.spare.lock().unwrap();
        if let Some(p) = self.pixels.get() {
            return Ok(p);
        }
        let mut buf = std::mem::take(&mut *spare);
        buf.resize(self.len(), 0);
        if let Err(e) = gpu.read_pixels(&mut buf) {
            *spare = buf;
            return Err(e.context("reading the frame back from the GPU"));
        }
        Ok(self.pixels.get_or_init(|| buf))
    }

    pub fn pixels_mut(&mut self) -> &mut [u8] {
        let len = self.len();
        if self.pixels.get().is_none() {
            let buf = std::mem::take(self.spare.get_mut().unwrap());
            let _ = self.pixels.set(buf);
        }
        let p = self.pixels.get_mut().expect("just set");
        p.resize(len, 0);
        p
    }
}

#[cfg(test)]
pub(crate) fn nv12_to_bgra(
    (w, h): (u32, u32),
    (y, y_stride): (&[u8], usize),
    (uv, uv_stride): (&[u8], usize),
    scratch: &mut Vec<u8>,
    out: &mut [u8],
) -> Result<()> {
    nv12_to_color((w, h), (y, y_stride), (uv, uv_stride), scratch, out, false)
}

#[cfg(any(test, target_os = "macos"))]
fn nv12_to_color(
    (w, h): (u32, u32),
    (y, y_stride): (&[u8], usize),
    (uv, uv_stride): (&[u8], usize),
    scratch: &mut Vec<u8>,
    out: &mut [u8],
    rgb: bool,
) -> Result<()> {
    use yuvutils_rs::{YuvBiPlanarImage, YuvConversionMode, YuvRange, YuvStandardMatrix};
    let (uv_row, uv_h) = ((w as usize).div_ceil(2) * 2, (h as usize).div_ceil(2));
    if w == 0
        || h == 0
        || y_stride < w as usize
        || y.len() < y_stride * (h as usize - 1) + w as usize
        || uv_stride < uv_row
        || uv.len() < uv_stride * (uv_h - 1) + uv_row
    {
        anyhow::bail!("unexpected NV12 layout");
    }
    let uv = if uv_stride == uv_row {
        &uv[..uv_row * uv_h]
    } else {
        scratch.clear();
        for row in uv.chunks(uv_stride).take(uv_h) {
            scratch.extend_from_slice(&row[..uv_row]);
        }
        scratch.as_slice()
    };
    let img = YuvBiPlanarImage {
        y_plane: y,
        y_stride: y_stride as u32,
        uv_plane: uv,
        uv_stride: uv_row as u32,
        width: w,
        height: h,
    };
    let convert = if rgb {
        yuvutils_rs::yuv_nv12_to_rgb
    } else {
        yuvutils_rs::yuv_nv12_to_bgra
    };
    convert(
        &img,
        out,
        w * if rgb { 3 } else { 4 },
        YuvRange::Limited,
        YuvStandardMatrix::Bt709,
        YuvConversionMode::Balanced,
    )
    .map_err(|e| anyhow!("color conversion failed: {e:?}"))
}

#[derive(Default)]
pub struct FramePool {
    frames: Vec<Arc<Frame>>,
}

impl FramePool {
    const MAX: usize = 6;

    pub fn checkout_with(
        &mut self,
        width: u32,
        height: u32,
        reuse: impl Fn(&GpuFrame) -> bool,
    ) -> Arc<Frame> {
        let free = |f: &Arc<Frame>| Arc::strong_count(f) == 1 && Arc::weak_count(f) == 0;
        // 取到唯一的 Frame 后还要复查纹理租约：RIV 的参考图不一定持有外层 Arc<Frame>。
        #[cfg(all(windows, target_arch = "x86_64"))]
        let reuse = |g: &GpuFrame| !g.leased() && reuse(g);
        let reusable = |f: &Arc<Frame>| f.gpu.as_ref().is_some_and(&reuse);
        let found = self
            .frames
            .iter()
            .position(|f| free(f) && reusable(f))
            .or_else(|| self.frames.iter().position(free));
        let Some(i) = found else {
            return Arc::new(Frame::empty(width, height));
        };
        let mut f = self.frames.swap_remove(i);
        let m = Arc::get_mut(&mut f).expect("unique");
        m.width = width;
        m.height = height;
        m.captured = Instant::now();
        if m.gpu.as_ref().is_some_and(|g| !reuse(g)) {
            m.gpu = None;
        }
        if let Some(p) = m.pixels.take() {
            *m.spare.get_mut().unwrap() = p;
        }
        f
    }

    pub fn checkout(&mut self, width: u32, height: u32) -> Arc<Frame> {
        self.checkout_with(width, height, |_| false)
    }

    pub fn keep(&mut self, f: &Arc<Frame>) {
        if self.frames.len() < Self::MAX {
            self.frames.push(f.clone());
        }
    }
}

#[derive(Default)]
pub struct CaptureUpdate {
    pub frame: Option<Arc<Frame>>,
    pub drawn: Option<Arc<Frame>>,
    pub cursor_visibility: Option<CursorVisibility>,
    pub cursor_here: Option<bool>,
    pub cursor_shape: Option<CursorShape>,
}

#[derive(Clone)]
pub struct CursorSnapshot {
    pub seq: u64,
    pub shape_seq: u64,
    pub visibility: CursorVisibility,
    pub here: bool,
    pub shape: Option<Arc<CursorShape>>,
}

pub struct FrameSlot {
    state: Mutex<SlotState>,
    cv: Condvar,
}

struct SlotState {
    seq: u64,
    frame: Option<Arc<Frame>>,
    drawn_seq: u64,
    drawn: Option<Arc<Frame>>,
    error: Option<String>,
    cursor: CursorSnapshot,
}

impl FrameSlot {
    fn new() -> Self {
        Self {
            state: Mutex::new(SlotState {
                seq: 0,
                frame: None,
                drawn_seq: 0,
                drawn: None,
                error: None,
                cursor: CursorSnapshot {
                    seq: 0,
                    shape_seq: 0,
                    visibility: CursorVisibility::Hidden,
                    here: true,
                    shape: None,
                },
            }),
            cv: Condvar::new(),
        }
    }

    fn publish(&self, u: CaptureUpdate) {
        let mut st = self.state.lock().unwrap();
        if let Some(f) = u.frame {
            st.seq += 1;
            st.frame = Some(f);
            st.error = None;
        }
        if let Some(f) = u.drawn {
            st.drawn_seq += 1;
            st.drawn = Some(f);
            st.error = None;
        }
        let mut cursor_changed = false;
        if let Some(v) = u.cursor_visibility
            && v != st.cursor.visibility
        {
            st.cursor.visibility = v;
            cursor_changed = true;
        }
        if let Some(here) = u.cursor_here
            && here != st.cursor.here
        {
            st.cursor.here = here;
            cursor_changed = true;
        }
        if let Some(shape) = u.cursor_shape
            && st.cursor.shape.as_deref() != Some(&shape)
        {
            st.cursor.shape = Some(Arc::new(shape));
            st.cursor.shape_seq += 1;
            cursor_changed = true;
        }
        if cursor_changed {
            st.cursor.seq += 1;
        }
        self.cv.notify_all();
    }

    pub fn cursor(&self) -> CursorSnapshot {
        self.state.lock().unwrap().cursor.clone()
    }

    pub fn wait_change(
        &self,
        frame_after: u64,
        cursor_after: u64,
        timeout: Duration,
        drawn: bool,
    ) -> (u64, u64) {
        self.wait_interruptible(frame_after, cursor_after, timeout, drawn, || false)
    }

    pub(super) fn wait_interruptible(
        &self,
        frame_after: u64,
        cursor_after: u64,
        timeout: Duration,
        drawn: bool,
        interrupted: impl Fn() -> bool,
    ) -> (u64, u64) {
        let st = self.state.lock().unwrap();
        let (st, _) = self
            .cv
            .wait_timeout_while(st, timeout, |s| {
                s.seq_of(drawn) <= frame_after && s.cursor.seq <= cursor_after && !interrupted()
            })
            .unwrap();
        (st.seq_of(drawn), st.cursor.seq)
    }

    fn clear_drawn(&self) {
        self.state.lock().unwrap().drawn = None;
    }

    fn set_error(&self, e: Option<String>) {
        self.state.lock().unwrap().error = e;
    }

    pub fn error(&self) -> Option<String> {
        self.state.lock().unwrap().error.clone()
    }

    pub fn try_newer(&self, after: u64, drawn: bool) -> Option<(u64, Arc<Frame>)> {
        let st = self.state.lock().unwrap();
        let seq = st.seq_of(drawn);
        if seq > after {
            let f = if drawn { &st.drawn } else { &st.frame };
            f.clone().map(|f| (seq, f))
        } else {
            None
        }
    }
}

impl SlotState {
    fn seq_of(&self, drawn: bool) -> u64 {
        match drawn {
            true if self.drawn.is_some() => self.drawn_seq,
            true => 0,
            false => self.seq,
        }
    }
}

trait Capturer {
    fn next(
        &mut self,
        timeout: Duration,
        pool: &mut FramePool,
        draw: bool,
    ) -> anyhow::Result<CaptureUpdate>;

    fn set_fps(&mut self, _fps: u8) {}

    fn set_max_short(&mut self, _max_short: u16) {}

    fn set_shows_cursor(&mut self, _shows_cursor: bool) {}
}

/// 系统显示器，或这次门户授权选中的屏幕。不能在不同授权之间复用采集或缓存的最后一帧。
#[derive(Clone)]
pub(super) enum Source {
    Display(u8),
    #[cfg(windows)]
    Window(Arc<window::Target>),
    #[cfg(target_os = "linux")]
    Wayland(super::wayland::Share, u8),
}

type Key = (u8, bool, u64);

#[derive(Clone, Copy)]
struct Want {
    fps: u8,
    max_short: u16,
    draw: bool,
}

fn combine_max_short(values: impl IntoIterator<Item = u16>) -> u16 {
    let mut best: Option<u16> = None;
    for v in values {
        if v == 0 {
            return 0;
        }
        best = Some(best.map_or(v, |prev| prev.max(v)));
    }
    best.unwrap_or(0)
}

struct CaptureShared {
    index: u8,
    key_draw: AtomicBool,
    source_id: u64,
    slot: FrameSlot,
    stop: AtomicBool,
    subs: Mutex<HashMap<u64, Want>>,
}

impl CaptureShared {
    fn hub_key(&self) -> Key {
        (
            self.index,
            self.key_draw.load(Ordering::Acquire),
            self.source_id,
        )
    }

    fn max_fps(&self) -> u8 {
        self.subs
            .lock()
            .unwrap()
            .values()
            .map(|w| w.fps)
            .max()
            .unwrap_or(30)
            .max(1)
    }

    fn desired_max_short(&self) -> u16 {
        combine_max_short(self.subs.lock().unwrap().values().map(|w| w.max_short))
    }

    fn wants_drawn(&self) -> bool {
        self.subs.lock().unwrap().values().any(|w| w.draw)
    }
}

pub struct Subscription {
    shared: Arc<CaptureShared>,
    id: u64,
}

// 每个编码器独立消费恢复信号，不能让共享采集的另一会话抢走通知。
pub(super) struct Recovery {
    capture: Weak<CaptureShared>,
    pending: AtomicBool,
}

impl Recovery {
    pub(super) fn take(&self) -> bool {
        self.pending.swap(false, Ordering::AcqRel)
    }
}

impl std::task::Wake for Recovery {
    fn wake(self: Arc<Self>) {
        if let Some(shared) = self.capture.upgrade() {
            let _guard = shared.slot.state.lock().unwrap();
            self.pending.store(true, Ordering::Release);
            shared.slot.cv.notify_all();
        }
    }
}

impl Subscription {
    pub(super) fn recovery(&self) -> Arc<Recovery> {
        Arc::new(Recovery {
            capture: Arc::downgrade(&self.shared),
            pending: AtomicBool::new(false),
        })
    }

    pub(super) fn index(&self) -> u8 {
        self.shared.index
    }

    pub fn slot(&self) -> &FrameSlot {
        &self.shared.slot
    }

    pub fn set_fps(&self, fps: u8) {
        if let Some(w) = self.shared.subs.lock().unwrap().get_mut(&self.id) {
            w.fps = fps;
        }
    }

    pub fn set_max_short(&self, max_short: u16) {
        if let Some(w) = self.shared.subs.lock().unwrap().get_mut(&self.id) {
            w.max_short = max_short;
        }
    }

    pub fn try_set_draw(&self, draw: bool) -> bool {
        if !cfg!(target_os = "macos") {
            if let Some(w) = self.shared.subs.lock().unwrap().get_mut(&self.id) {
                w.draw = draw;
                return true;
            }
            return false;
        }
        let mut hub = HUB.lock().unwrap_or_else(|e| e.into_inner());
        let mut subs = self.shared.subs.lock().unwrap_or_else(|e| e.into_inner());
        let old_draw = self.shared.key_draw.load(Ordering::Acquire);
        if old_draw == draw {
            if let Some(w) = subs.get_mut(&self.id) {
                w.draw = draw;
                return true;
            }
            return false;
        }
        if subs.len() != 1 || !subs.contains_key(&self.id) {
            return false;
        }
        let new_key = (self.shared.index, draw, self.shared.source_id);
        if hub
            .get(&new_key)
            .and_then(Weak::upgrade)
            .is_some_and(|s| !s.stop.load(Ordering::Acquire))
        {
            return false;
        }
        let old_key = (self.shared.index, old_draw, self.shared.source_id);
        if hub
            .get(&old_key)
            .is_some_and(|w| std::ptr::eq(w.as_ptr(), Arc::as_ptr(&self.shared)))
        {
            hub.remove(&old_key);
        }
        self.shared.key_draw.store(draw, Ordering::Release);
        hub.insert(new_key, Arc::downgrade(&self.shared));
        if let Some(w) = subs.get_mut(&self.id) {
            w.draw = draw;
        }
        true
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut hub = HUB.lock().unwrap_or_else(|e| e.into_inner());
        let mut subs = self.shared.subs.lock().unwrap_or_else(|e| e.into_inner());
        subs.remove(&self.id);
        if subs.is_empty() {
            self.shared.stop.store(true, Ordering::Release);
            let key = self.shared.hub_key();
            if hub
                .get(&key)
                .is_some_and(|w| std::ptr::eq(w.as_ptr(), Arc::as_ptr(&self.shared)))
            {
                hub.remove(&key);
            }
        }
    }
}

type Hub = HashMap<Key, Weak<CaptureShared>>;
static HUB: LazyLock<Mutex<Hub>> = LazyLock::new(Default::default);
static NEXT_SUB: AtomicU64 = AtomicU64::new(1);

pub fn subscribe(index: u8, fps: u8, max_short: u16, draw: bool) -> Subscription {
    Source::Display(index).subscribe(fps, max_short, draw)
}

impl Source {
    pub(super) fn index(&self) -> u8 {
        match self {
            Self::Display(i) => *i,
            #[cfg(windows)]
            Self::Window(_) => 0,
            #[cfg(target_os = "linux")]
            Self::Wayland(_, i) => *i,
        }
    }

    fn source_id(&self) -> u64 {
        match self {
            Self::Display(_) => 0,
            #[cfg(windows)]
            Self::Window(target) => target.source,
            #[cfg(target_os = "linux")]
            Self::Wayland(super::wayland::Share::Portal(session), _) => session.id,
            #[cfg(target_os = "linux")]
            Self::Wayland(super::wayland::Share::Wlr(session), _) => session.id,
        }
    }

    fn open(&self, fps: u8, max_short: u16, draw: bool) -> Result<Box<dyn Capturer>> {
        match self {
            Self::Display(i) => open(*i, fps, max_short, draw),
            #[cfg(windows)]
            Self::Window(target) => window::open(target.clone(), fps),
            #[cfg(target_os = "linux")]
            Self::Wayland(super::wayland::Share::Wlr(desktop), i) => Ok(Box::new(wlr::Capture::open(desktop, *i)?)),
            #[cfg(target_os = "linux")]
            Self::Wayland(super::wayland::Share::Portal(session), i) => {
                Ok(Box::new(wayland::PipeWireCapturer::open(session, *i)?))
            }
        }
    }

    pub(super) fn subscribe(&self, fps: u8, max_short: u16, draw: bool) -> Subscription {
        let index = self.index();
        let source_id = self.source_id();
        let key_draw = cfg!(target_os = "macos") && draw;
        let key = (index, key_draw, source_id);
        let want = Want {
            fps,
            max_short,
            draw,
        };
        let mut hub = HUB.lock().unwrap_or_else(|e| e.into_inner());
        let id = NEXT_SUB.fetch_add(1, Ordering::Relaxed);
        if let Some(shared) = hub.get(&key).and_then(Weak::upgrade)
            && !shared.stop.load(Ordering::Acquire)
        {
            shared
                .subs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id, want);
            return Subscription { shared, id };
        }
        let shared = Arc::new(CaptureShared {
            index,
            key_draw: AtomicBool::new(key_draw),
            source_id,
            slot: FrameSlot::new(),
            stop: AtomicBool::new(false),
            subs: Mutex::new(HashMap::from([(id, want)])),
        });
        hub.insert(key, Arc::downgrade(&shared));
        let thread_shared = shared.clone();
        let source = self.clone();
        if let Err(e) = std::thread::Builder::new()
            .name(format!("airhand-capture-{index}"))
            .spawn(move || capture_loop(thread_shared, source))
        {
            warn!(screen = index, "can't spawn capture thread: {e}");
            shared.stop.store(true, Ordering::Release);
            shared
                .slot
                .set_error(Some(format!("can't spawn capture thread: {e}")));
            let hub_key = shared.hub_key();
            if hub
                .get(&hub_key)
                .is_some_and(|w| std::ptr::eq(w.as_ptr(), Arc::as_ptr(&shared)))
            {
                hub.remove(&hub_key);
            }
        }
        Subscription { shared, id }
    }
}

const REPORT_AFTER: u32 = 4;

fn capture_loop(shared: Arc<CaptureShared>, source: Source) {
    struct StopOnExit<'a>(&'a AtomicBool);
    impl Drop for StopOnExit<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    let _stop = StopOnExit(&shared.stop);
    let index = shared.index;
    let mut max_short = shared.desired_max_short();
    let mut shows_cursor = cfg!(target_os = "macos") && shared.wants_drawn();
    info!(
        screen = index,
        max_short,
        system_cursor = shows_cursor,
        "capture started"
    );
    raise_priority();
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
        };
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut pool = FramePool::default();
    let mut cap: Option<Box<dyn Capturer>> = None;
    let mut failures = 0u32;
    let mut fps = shared.max_fps();
    let mut pacer = Pacer::new(fps);
    while !shared.stop.load(Ordering::Acquire) {
        let c = match cap.as_mut() {
            Some(c) => c,
            None => {
                let open_fps = shared.max_fps();
                let open_short = shared.desired_max_short();
                let open_cursor = cfg!(target_os = "macos") && shared.wants_drawn();
                match source.open(open_fps, open_short, open_cursor) {
                    Ok(c) => {
                        failures = 0;
                        fps = shared.max_fps();
                        max_short = shared.desired_max_short();
                        shows_cursor = cfg!(target_os = "macos") && shared.wants_drawn();
                        pacer.set_fps(fps);
                        cap.insert(c)
                    }
                    Err(e) => {
                        #[cfg(windows)]
                        if let Source::Window(target) = &source {
                            warn!("can't capture the selected window: {e:#}");
                            target.fail();
                            break;
                        }
                        failures += 1;
                        if failures == 1 || failures.is_multiple_of(20) {
                            warn!(screen = index, "can't open capture: {e:#}");
                        }
                        let permission = super::missing_permission(&e);
                        if permission || failures >= REPORT_AFTER {
                            shared
                                .slot
                                .set_error((!permission).then(|| wire_detail(&e)));
                        }
                        for _ in 0..5 {
                            if shared.stop.load(Ordering::Acquire) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        continue;
                    }
                }
            }
        };
        let max_fps = shared.max_fps();
        if max_fps != fps {
            fps = max_fps;
            c.set_fps(fps);
            pacer.set_fps(fps);
        }
        let desired_short = shared.desired_max_short();
        if desired_short != max_short {
            max_short = desired_short;
            c.set_max_short(max_short);
        }
        if cfg!(target_os = "macos") {
            let desired_cursor = shared.wants_drawn();
            if desired_cursor != shows_cursor {
                shows_cursor = desired_cursor;
                c.set_shows_cursor(shows_cursor);
            }
        }
        let wait = pacer.wait(Instant::now());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        let draw = shared.wants_drawn();
        if !draw {
            shared.slot.clear_drawn();
        }
        match c.next(Duration::from_millis(100), &mut pool, draw) {
            Ok(u) => {
                if let Some(f) = u.frame.as_ref().or(u.drawn.as_ref()) {
                    pacer.done(f.captured);
                }
                if u.frame.is_some()
                    || u.drawn.is_some()
                    || u.cursor_visibility.is_some()
                    || u.cursor_here.is_some()
                    || u.cursor_shape.is_some()
                {
                    shared.slot.publish(u);
                }
            }
            Err(e) => {
                #[cfg(windows)]
                if let Source::Window(target) = &source {
                    // 不按句柄重新打开：这个窗口可能已经销毁、句柄被另一个窗口复用了。
                    warn!("window capture interrupted: {e:#}");
                    target.fail();
                    break;
                }
                info!(screen = index, "capture interrupted, reopening: {e:#}");
                cap = None;
                pool = FramePool::default();
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    info!(screen = index, "capture stopped");
}

pub(crate) fn wire_detail(e: &anyhow::Error) -> String {
    let part = |c: &(dyn std::error::Error + 'static)| -> String {
        #[cfg(windows)]
        if let Some(w) = c.downcast_ref::<windows::core::Error>() {
            return w.code().to_string();
        }
        #[cfg(target_os = "linux")]
        if let Some(p) = c.downcast_ref::<crate::host::audio::pulse::PulseError>() {
            return format!("PulseAudio error {}", p.code());
        }
        match c.downcast_ref::<std::io::Error>() {
            Some(io) => match io.raw_os_error() {
                Some(code) => format!("{:?} (os error {code})", io.kind()),
                None => io.to_string(),
            },
            None => c.to_string(),
        }
    };
    e.chain().map(part).collect::<Vec<_>>().join(": ")
}

#[cfg(windows)]
fn open(index: u8, _fps: u8, _max_short: u16, _cursor: bool) -> anyhow::Result<Box<dyn Capturer>> {
    Ok(Box::new(dxgi::DxgiCapturer::open(index)?))
}

#[cfg(target_os = "linux")]
fn open(index: u8, _fps: u8, _max_short: u16, _cursor: bool) -> anyhow::Result<Box<dyn Capturer>> {
    anyhow::ensure!(
        !super::wayland::active(),
        "Wayland capture requires a portal session"
    );
    Ok(Box::new(x11::X11Capturer::open(index)?))
}

#[cfg(target_os = "macos")]
fn open(index: u8, fps: u8, max_short: u16, cursor: bool) -> anyhow::Result<Box<dyn Capturer>> {
    Ok(Box::new(sck::SckCapturer::open(
        index, fps, max_short, cursor,
    )?))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn open(_index: u8, _fps: u8, _max_short: u16, _cursor: bool) -> anyhow::Result<Box<dyn Capturer>> {
    anyhow::bail!("screen capture isn't supported on this platform yet")
}

pub fn displays() -> Vec<DisplayInfo> {
    try_displays().unwrap_or_default()
}

/// 补屏要区分成功列出的空桌面和枚举失败；后者不能用来决定是否重启设备。
pub(super) fn try_displays() -> Option<Vec<DisplayInfo>> {
    #[cfg(windows)]
    {
        super::dpi_aware(dxgi::displays)
            .inspect_err(|e| tracing::debug!("can't list DXGI displays: {e:#}"))
            .ok()
    }
    #[cfg(target_os = "linux")]
    {
        if super::wayland::active() {
            return Some(Vec::new());
        }
        super::x11::displays()
            .inspect_err(|e| warn!("can't list displays: {e:#}"))
            .ok()
    }
    #[cfg(target_os = "macos")]
    {
        Some(super::macos::display_infos())
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

pub(crate) fn raise_priority() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
        };
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
    #[cfg(target_os = "macos")]
    super::macos::raise_thread_qos();
}

#[cfg(test)]
mod tests {
    use anyhow::Context;

    /// 用合成画面跑真实的编码管线，不打开系统显示器。另一个订阅者一直在看，
    /// 暂停的会话既不能影响它，也不能在恢复后接着发旧编码器的增量帧。
    #[tokio::test]
    async fn suspending_video_releases_capture_and_resumes_with_a_keyframe() {
        use super::super::pipeline::{Config, Pipeline};
        use super::*;
        use airhand_link::{flow::Flow, host::queue};
        use airhand_proto::{media::VideoHeader, session::QualitySettings};
        use tokio::sync::mpsc;

        let settings = QualitySettings::default();
        let source = Source::Display(u8::MAX);
        let key = (source.index(), false, source.source_id());
        let shared = Arc::new(CaptureShared {
            index: source.index(),
            key_draw: AtomicBool::new(false),
            source_id: source.source_id(),
            slot: FrameSlot::new(),
            stop: AtomicBool::new(false),
            subs: Mutex::default(),
        });
        HUB.lock().unwrap().insert(key, Arc::downgrade(&shared));
        let _other = source.subscribe(settings.fps, settings.max_short, false);
        let (out, _control, _bulk) = queue::channel();
        let (video, mut rx) = mpsc::channel(4);
        let flow = Arc::new(Flow::default());
        let start = || {
            Pipeline::start(Config {
                stream: 0,
                display: source.clone(),
                settings,
                video: video.clone(),
                out: out.clone(),
                flow: flow.clone(),
                metrics: Arc::default(),
                cursor: Arc::default(),
            })
        };
        for color in [0, 255] {
            shared.slot.publish(CaptureUpdate {
                frame: Some(Arc::new(Frame::from_pixels(
                    640,
                    480,
                    vec![color; 640 * 480 * 4],
                    Instant::now(),
                ))),
                ..Default::default()
            });
            assert!(rx.try_recv().is_err());
            let next = flow.next_seq();
            let mut slot = Some(start());
            let packet = tokio::time::timeout(Duration::from_secs(10), rx.recv())
                .await
                .unwrap()
                .unwrap();
            let header = VideoHeader::decode(&packet[4..]).unwrap();
            assert!(header.key && header.reference.is_none());
            assert_eq!(header.seq, next);
            assert_eq!(shared.subs.lock().unwrap().len(), 2);
            // 不确认最后一帧。暂停仍应退出并清空在途窗口，但不重置帧序号。
            Pipeline::suspend(&mut slot).await;
            assert!(slot.is_none() && flow.next_seq() > next);
            assert!(flow.wait_room(1 << 30, &AtomicBool::new(false), Duration::ZERO));
            assert_eq!(shared.subs.lock().unwrap().len(), 1);
            while rx.try_recv().is_ok() {}
        }
    }

    #[test]
    fn nv12_with_padded_rows() {
        let (w, h) = (6u32, 4u32);
        let y_row = [63, 63, 63, 63, 32, 32];
        let uv_row = [102, 240, 102, 240, 240, 118];
        let tight_y = y_row.repeat(h as usize);
        let tight_uv = uv_row.repeat(h as usize / 2);
        let pad = |row: &[u8], stride: usize, n: usize| -> Vec<u8> {
            (0..n)
                .flat_map(|_| {
                    let mut r = row.to_vec();
                    r.resize(stride, 0xEE);
                    r
                })
                .collect()
        };
        let mut scratch = Vec::new();
        let mut want = vec![0u8; (w * h * 4) as usize];
        super::nv12_to_bgra(
            (w, h),
            (&tight_y, 6),
            (&tight_uv, 6),
            &mut scratch,
            &mut want,
        )
        .unwrap();
        let mut got = vec![0u8; want.len()];
        let (py, puv) = (
            pad(&y_row, 64, h as usize),
            pad(&uv_row, 64, h as usize / 2),
        );
        super::nv12_to_bgra((w, h), (&py, 64), (&puv, 64), &mut scratch, &mut got).unwrap();
        assert_eq!(got, want);
        let mut rgb = vec![0; (w * h * 3) as usize];
        super::nv12_to_color((w, h), (&py, 64), (&puv, 64), &mut scratch, &mut rgb, true).unwrap();
        for (pixel, bgra) in rgb.chunks_exact(3).zip(want.chunks_exact(4)) {
            assert_eq!(pixel, [bgra[2], bgra[1], bgra[0]]);
        }
        let px = |x: usize| &want[x * 4..x * 4 + 4];
        let near = |p: &[u8], bgr: [u8; 3]| p[..3].iter().zip(bgr).all(|(a, b)| a.abs_diff(b) <= 3);
        assert!(near(px(0), [0, 0, 255]), "red: {:?}", px(0));
        assert!(near(px(5), [255, 0, 0]), "blue: {:?}", px(5));
        assert!(
            super::nv12_to_bgra((w, h), (&py[..100], 64), (&puv, 64), &mut scratch, &mut got)
                .is_err()
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn drawn_channel() {
        use std::sync::Arc;
        use std::time::{Duration, Instant};
        let raw = super::subscribe(0, 30, 1080, false);
        let drawn = super::subscribe(0, 30, 720, true);
        assert!(Arc::ptr_eq(&raw.shared, &drawn.shared), "one capture");
        let (seq, _) = drawn
            .slot()
            .wait_change(0, u64::MAX, Duration::from_secs(3), true);
        assert!(seq > 0, "a frame with the cursor");
        let (_, d) = drawn.slot().try_newer(0, true).unwrap();
        let (_, r) = raw.slot().try_newer(0, false).unwrap();
        println!(
            "{}x{}, the cursor is drawn on it: {}",
            d.width,
            d.height,
            !Arc::ptr_eq(&d, &r)
        );
        drop(drawn);
        let started = Instant::now();
        while raw.slot().try_newer(0, true).is_some() {
            assert!(started.elapsed() < Duration::from_secs(2), "not cleared");
            std::thread::sleep(Duration::from_millis(20));
        }
        let (seq, _) = raw
            .slot()
            .wait_change(0, u64::MAX, Duration::from_millis(50), true);
        assert_eq!(seq, 0);
    }

    #[test]
    fn wire_detail_has_no_os_text() {
        let io = std::io::Error::from_raw_os_error(5);
        let kind = io.kind();
        let e = Err::<(), _>(io).context("DuplicateOutput").unwrap_err();
        assert_eq!(
            super::wire_detail(&e),
            format!("DuplicateOutput: {kind:?} (os error 5)")
        );

        #[cfg(windows)]
        {
            use windows::core::HRESULT;
            let w = windows::core::Error::from_hresult(HRESULT(0x887A0026_u32 as i32));
            let e = Err::<(), _>(w).context("AcquireNextFrame").unwrap_err();
            assert_eq!(super::wire_detail(&e), "AcquireNextFrame: 0x887A0026");
        }
    }

    #[test]
    fn combine_max_short_semantics() {
        assert_eq!(super::combine_max_short([]), 0);
        assert_eq!(super::combine_max_short([720]), 720);
        assert_eq!(super::combine_max_short([720, 1080, 900]), 1080);
        assert_eq!(super::combine_max_short([720, 0, 1080]), 0);
        assert_eq!(super::combine_max_short([0]), 0);
    }
}
