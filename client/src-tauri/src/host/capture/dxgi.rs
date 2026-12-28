mod hdr;
mod hybrid;

pub use hybrid::ignore_gpu_preference;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airhand_proto::session::{CursorShape, DisplayInfo};
use anyhow::{Context, Result, anyhow, bail};
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11Multithread, ID3D11Texture2D, ID3D11VideoDevice,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_MODE_ROTATION,
    DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
    DXGI_OUTPUT_DESC, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1, IDXGIOutput1,
    IDXGIOutput5, IDXGIOutputDuplication, IDXGIResource,
};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSOR_SUPPRESSED, CURSORINFO, GetCursorInfo,
};
use windows::core::Interface;

use super::overlay::{self, CursorBitmap};
use super::{CaptureUpdate, Capturer, CursorVisibility, Frame, FramePool};

pub struct D3dSource {
    id: u64,
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    luid: u64,
    staging: Mutex<Option<(ID3D11Texture2D, u32, u32)>>,
}

unsafe impl Send for D3dSource {}
unsafe impl Sync for D3dSource {}

impl D3dSource {
    pub(crate) fn new(device: ID3D11Device, ctx: ID3D11DeviceContext) -> Result<Self> {
        unsafe {
            device
                .cast::<ID3D11VideoDevice>()
                .context("the device has no video support")?;
            let mt: ID3D11Multithread = ctx.cast().context("ID3D11Multithread")?;
            let _ = mt.SetMultithreadProtected(true);
            let adapter = device.cast::<IDXGIDevice>()?.GetAdapter()?;
            Ok(Self {
                id: super::next_source(),
                luid: adapter_luid(&adapter)?,
                device,
                ctx,
                staging: Mutex::new(None),
            })
        }
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }

    pub fn context(&self) -> &ID3D11DeviceContext {
        &self.ctx
    }

    pub fn luid(&self) -> u64 {
        self.luid
    }
}

pub(crate) fn adapter_luid(adapter: &IDXGIAdapter) -> Result<u64> {
    let desc = unsafe { adapter.GetDesc() }.context("IDXGIAdapter::GetDesc")?;
    let l = desc.AdapterLuid;
    Ok(((l.HighPart as u32 as u64) << 32) | l.LowPart as u64)
}

pub(crate) fn adapter1_luid(adapter: &IDXGIAdapter1) -> Result<u64> {
    let desc = unsafe { adapter.GetDesc1() }.context("IDXGIAdapter1::GetDesc1")?;
    let l = desc.AdapterLuid;
    Ok(((l.HighPart as u32 as u64) << 32) | l.LowPart as u64)
}

/// 虚拟显示器能用的显卡：跳过软件渲染与重复 LUID，编码能力相同时沿用 MttVDD 的显存降序顺序。
pub(crate) fn hardware_adapters() -> Result<Vec<(String, IDXGIAdapter1)>> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.context("CreateDXGIFactory1")?;
    let mut seen_luids = std::collections::HashSet::new();
    let mut adapters = Vec::new();
    let mut i = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
        i += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
            || (desc.VendorId == 0x1414 && desc.DeviceId == 0x008c)
        {
            continue;
        }
        let l = desc.AdapterLuid;
        let luid = ((l.HighPart as u32 as u64) << 32) | l.LowPart as u64;
        if !seen_luids.insert(luid) {
            continue;
        }
        let name = desc
            .Description
            .split(|&c| c == 0)
            .next()
            .unwrap_or_default();
        let name = String::from_utf16_lossy(name).trim().to_string();
        if !name.is_empty() {
            adapters.push((desc.DedicatedVideoMemory, (name, adapter)));
        }
    }
    adapters.sort_by_key(|(memory, _)| std::cmp::Reverse(*memory));
    Ok(adapters.into_iter().map(|(_, gpu)| gpu).collect())
}

#[derive(Clone)]
pub struct GpuFrame {
    source: Arc<D3dSource>,
    texture: ID3D11Texture2D,
    // RIV 可能保留纹理作下一帧或无损桌面的参考。COM 引用不会阻止采集池写入。
    #[cfg(target_arch = "x86_64")]
    lease: Arc<()>,
    width: u32,
    height: u32,
    rotation: Rotation,
}

unsafe impl Send for GpuFrame {}
unsafe impl Sync for GpuFrame {}

impl GpuFrame {
    pub(crate) fn new(source: Arc<D3dSource>, w: u32, h: u32, rotation: Rotation) -> Result<Self> {
        Ok(Self {
            texture: Self::allocate(&source, w, h, 0)?,
            #[cfg(target_arch = "x86_64")]
            lease: Arc::new(()),
            source,
            width: w,
            height: h,
            rotation,
        })
    }

    pub(super) fn allocate(
        source: &D3dSource,
        w: u32,
        h: u32,
        misc: u32,
    ) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: misc,
        };
        let mut tex = None;
        unsafe { source.device.CreateTexture2D(&desc, None, Some(&mut tex)) }
            .context("CreateTexture2D")?;
        tex.ok_or_else(|| anyhow!("the texture is null"))
    }

    pub fn source(&self) -> u64 {
        self.source.id
    }

    pub fn d3d(&self) -> &Arc<D3dSource> {
        &self.source
    }

    pub fn texture(&self) -> &ID3D11Texture2D {
        &self.texture
    }

    #[cfg(target_arch = "x86_64")]
    pub(crate) fn lease(&self) -> Arc<()> {
        self.lease.clone()
    }

    #[cfg(target_arch = "x86_64")]
    pub(crate) fn leased(&self) -> bool {
        Arc::strong_count(&self.lease) > 1
    }

    pub fn texture_size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn rotation_degrees(&self) -> u32 {
        match self.rotation {
            Rotation::None => 0,
            Rotation::R90 => 90,
            Rotation::R180 => 180,
            Rotation::R270 => 270,
        }
    }

    fn reusable(&self, source: &D3dSource, w: u32, h: u32) -> bool {
        self.source.id == source.id && (self.width, self.height) == (w, h)
    }

    pub(super) fn read_pixels(&self, out: &mut [u8]) -> Result<()> {
        let src = &*self.source;
        let (w, h) = (self.width, self.height);
        let mut staging = src.staging.lock().unwrap();
        let tex = match &*staging {
            Some((t, sw, sh)) if (*sw, *sh) == (w, h) => t.clone(),
            _ => {
                let t = staging_texture(&src.device, w, h)?;
                *staging = Some((t.clone(), w, h));
                t
            }
        };
        unsafe {
            src.ctx.CopyResource(&tex, &self.texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            src.ctx
                .Map(&tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .context("Map")?;
            let _unmap = UnmapGuard(&src.ctx, &tex);
            copy_mapped(&mapped, w, h, self.rotation, out)?;
        }
        Ok(())
    }
}

struct UnmapGuard<'a>(&'a ID3D11DeviceContext, &'a ID3D11Texture2D);

impl Drop for UnmapGuard<'_> {
    fn drop(&mut self) {
        unsafe { self.0.Unmap(self.1, 0) };
    }
}

struct FrameGuard {
    dup: Option<IDXGIOutputDuplication>,
    res: Option<IDXGIResource>,
}

impl Drop for FrameGuard {
    fn drop(&mut self) {
        self.res = None;
        if let Some(dup) = self.dup.take() {
            let _ = unsafe { dup.ReleaseFrame() };
        }
    }
}

fn staging_texture(device: &ID3D11Device, w: u32, h: u32) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut tex = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex)) }.context("CreateTexture2D")?;
    tex.ok_or_else(|| anyhow!("staging texture is null"))
}

unsafe fn copy_mapped(
    mapped: &D3D11_MAPPED_SUBRESOURCE,
    w: u32,
    h: u32,
    rotation: Rotation,
    dst: &mut [u8],
) -> Result<()> {
    let row = (w as usize).checked_mul(4).context("frame width overflow")?;
    let pitch = mapped.RowPitch as usize;
    let src = mapped.pData as *const u8;
    if w == 0 || h == 0 || src.is_null() || pitch < row {
        bail!("invalid mapped DXGI surface");
    }
    let total = row
        .checked_mul(h as usize)
        .context("frame buffer size overflow")?;
    if dst.len() < total {
        bail!("destination buffer too small: {} < {total}", dst.len());
    }
    unsafe {
        if rotation != Rotation::None {
            let len = pitch
                .checked_mul(h as usize - 1)
                .and_then(|v| v.checked_add(row))
                .context("mapped surface size overflow")?;
            let src = std::slice::from_raw_parts(src, len);
            copy_rotated(src, w as usize, h as usize, pitch, rotation, dst);
        } else if pitch == row {
            std::ptr::copy_nonoverlapping(src, dst.as_mut_ptr(), total);
        } else {
            for y in 0..h as usize {
                std::ptr::copy_nonoverlapping(
                    src.add(y * pitch),
                    dst.as_mut_ptr().add(y * row),
                    row,
                );
            }
        }
    }
    Ok(())
}

pub(crate) fn create_device(
    adapter: &IDXGIAdapter1,
) -> Result<(ID3D11Device, ID3D11DeviceContext, bool)> {
    let levels: [D3D_FEATURE_LEVEL; 4] = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let create = |flags: D3D11_CREATE_DEVICE_FLAG| unsafe {
        let mut device: Option<ID3D11Device> = None;
        let mut ctx: Option<ID3D11DeviceContext> = None;
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            flags,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut ctx),
        )
        .context("D3D11CreateDevice")?;
        let device = device.ok_or_else(|| anyhow!("D3D11 device is null"))?;
        let ctx = ctx.ok_or_else(|| anyhow!("D3D11 context is null"))?;
        anyhow::Ok((device, ctx))
    };
    match create(D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT) {
        Ok((d, c)) => Ok((d, c, true)),
        Err(e) => {
            tracing::debug!("no D3D11 video support: {e:#}");
            let (d, c) = create(D3D11_CREATE_DEVICE_BGRA_SUPPORT)?;
            Ok((d, c, false))
        }
    }
}

struct Output {
    adapter: IDXGIAdapter1,
    output: IDXGIOutput1,
    desc: DXGI_OUTPUT_DESC,
}

fn outputs() -> Result<Vec<Output>> {
    ignore_gpu_preference();
    let mut list = Vec::new();
    // 枚举到末尾才是 NOT_FOUND。其它错误不影响已经找到的显示器，但不能把失败当成确定的无屏。
    let mut failure = None;
    let mut remember = |e: &windows::core::Error| {
        if e.code() != DXGI_ERROR_NOT_FOUND {
            failure = Some(e.clone());
        }
    };
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().context("CreateDXGIFactory1")?;
        let mut ai = 0;
        while let Ok(adapter) = factory.EnumAdapters1(ai).inspect_err(&mut remember) {
            ai += 1;
            let mut oi = 0;
            while let Ok(output) = adapter.EnumOutputs(oi).inspect_err(&mut remember) {
                oi += 1;
                let Ok(desc) = output.GetDesc().inspect_err(&mut remember) else {
                    continue;
                };
                if !desc.AttachedToDesktop.as_bool() {
                    continue;
                }
                let Ok(output) = output.cast::<IDXGIOutput1>().inspect_err(&mut remember) else {
                    continue;
                };
                list.push(Output {
                    adapter: adapter.clone(),
                    output,
                    desc,
                });
            }
        }
    }
    if list.is_empty()
        && let Some(e) = failure
    {
        return Err(e).context("enumerating DXGI outputs");
    }
    list.sort_by_key(|o| {
        let r = o.desc.DesktopCoordinates;
        (!is_primary(&o.desc), r.left, r.top)
    });
    Ok(list)
}

fn is_primary(desc: &DXGI_OUTPUT_DESC) -> bool {
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetMonitorInfoW(desc.Monitor, &mut mi).as_bool() {
            return mi.dwFlags & 1 != 0;
        }
    }
    let r = desc.DesktopCoordinates;
    r.left == 0 && r.top == 0
}

pub fn displays() -> Result<Vec<DisplayInfo>> {
    Ok(outputs()?
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let r = o.desc.DesktopCoordinates;
            let raw = String::from_utf16_lossy(&o.desc.DeviceName);
            let name = raw
                .trim_end_matches('\0')
                .trim_start_matches(r"\\.\")
                .to_string();
            DisplayInfo {
                index: i as u8,
                name,
                x: r.left,
                y: r.top,
                width: (r.right - r.left) as u32,
                height: (r.bottom - r.top) as u32,
                primary: is_primary(&o.desc),
            }
        })
        .collect())
}

const DESKTOP_FORMATS: [DXGI_FORMAT; 2] =
    [DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT];

pub struct DxgiCapturer {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    dup: IDXGIOutputDuplication,
    pixels: hdr::DesktopPixels,
    gpu: Option<Arc<D3dSource>>,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
    first: bool,
    shape_buf: Vec<u8>,
    hw_cursor: bool,
    virtual_screen: bool,
    cursor_visibility: CursorVisibility,
    desktop: RECT,
    rotation: Rotation,
    pointer: Pointer,
    last: Option<Arc<Frame>>,
    drawn_fresh: bool,
    pointer_staging: PointerStaging,
}

#[derive(Default)]
struct PointerStaging(Option<(ID3D11Texture2D, u32, u32)>);

impl PointerStaging {
    fn get(&mut self, device: &ID3D11Device, w: u32, h: u32) -> Result<ID3D11Texture2D> {
        if let Some((t, sw, sh)) = &self.0
            && *sw >= w
            && *sh >= h
        {
            return Ok(t.clone());
        }
        let (w, h) = (w.div_ceil(64) * 64, h.div_ceil(64) * 64);
        let t = staging_texture(device, w, h)?;
        self.0 = Some((t.clone(), w, h));
        Ok(t)
    }
}

#[derive(Default)]
struct Pointer {
    visible: bool,
    pos: (i32, i32),
    bitmap: Option<Arc<CursorBitmap>>,
}

unsafe impl Send for DxgiCapturer {}

impl DxgiCapturer {
    pub fn open(index: u8) -> Result<Self> {
        crate::host::desktop::follow();
        let outs = outputs()?;
        let o = outs
            .get(index as usize)
            .ok_or_else(|| anyhow!("display {index} doesn't exist"))?;
        let (device, ctx, video) = create_device(&o.adapter)?;
        let gpu = if video {
            match D3dSource::new(device.clone(), ctx.clone()) {
                Ok(s) => Some(Arc::new(s)),
                Err(e) => {
                    tracing::info!("frames will be read back from the GPU: {e:#}");
                    None
                }
            }
        } else {
            tracing::info!("no D3D11 video support, frames will be read back from the GPU");
            None
        };
        unsafe {
            let dup = match o.output.cast::<IDXGIOutput5>() {
                Ok(o5) => match o5.DuplicateOutput1(&device, 0, &DESKTOP_FORMATS) {
                    Ok(d) => d,
                    Err(e) => {
                        tracing::debug!(
                            "DuplicateOutput1 failed ({}), trying DuplicateOutput",
                            e.code()
                        );
                        o.output
                            .DuplicateOutput(&device)
                            .context("DuplicateOutput")?
                    }
                },
                Err(_) => o
                    .output
                    .DuplicateOutput(&device)
                    .context("DuplicateOutput")?,
            };
            let desc = dup.GetDesc();
            if !DESKTOP_FORMATS.contains(&desc.ModeDesc.Format) {
                let format = desc.ModeDesc.Format;
                bail!("unsupported desktop pixel format: {format:?}");
            }
            let rotation = Rotation::from_dxgi(desc.Rotation);
            if rotation != Rotation::None {
                tracing::info!(index, ?rotation, "the display is rotated");
            }
            let device_name = String::from_utf16_lossy(&o.desc.DeviceName)
                .trim_end_matches(char::from(0))
                .to_string();
            let virtual_screen = crate::host::virtual_display::is_virtual_gdi(&device_name);
            Ok(Self {
                device,
                ctx,
                dup,
                pixels: hdr::DesktopPixels::new(o.desc.DeviceName),
                gpu,
                staging: None,
                first: true,
                shape_buf: Vec::new(),
                hw_cursor: true,
                virtual_screen,
                cursor_visibility: CursorVisibility::Shown,
                desktop: o.desc.DesktopCoordinates,
                rotation,
                pointer: Pointer::default(),
                last: None,
                drawn_fresh: false,
                pointer_staging: PointerStaging::default(),
            })
        }
    }

    fn staging(&mut self, w: u32, h: u32) -> Result<ID3D11Texture2D> {
        if let Some((t, sw, sh)) = &self.staging
            && *sw == w
            && *sh == h
        {
            return Ok(t.clone());
        }
        let tex = staging_texture(&self.device, w, h)?;
        self.staging = Some((tex.clone(), w, h));
        Ok(tex)
    }

    fn copy(&mut self, tex: &ID3D11Texture2D, pool: &mut FramePool) -> Result<Copied> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut desc) };
        let (w, h) = (desc.Width, desc.Height);
        let Some(source) = &self.gpu else {
            let staging = self.staging(w, h)?;
            self.pixels
                .copy(&self.device, &self.ctx, tex, &desc, &staging, true)?;
            return Ok(Copied::Staging(staging, w, h));
        };
        let (fw, fh) = self.rotation.rotated_size(w, h);
        let mut frame = pool.checkout_with(fw, fh, |g| g.reusable(source, w, h));
        let f = Arc::get_mut(&mut frame).expect("unique frame");
        if f.gpu.is_none() {
            f.gpu = Some(GpuFrame::new(source.clone(), w, h, self.rotation)?);
        }
        let g = f.gpu.as_mut().expect("just set");
        g.rotation = self.rotation;
        self.pixels
            .copy(&self.device, &self.ctx, tex, &desc, &g.texture, false)?;
        unsafe { self.ctx.Flush() };
        Ok(Copied::Gpu(frame))
    }
}

enum Copied {
    Gpu(Arc<Frame>),
    Staging(ID3D11Texture2D, u32, u32),
}

impl Capturer for DxgiCapturer {
    fn next(
        &mut self,
        timeout: Duration,
        pool: &mut FramePool,
        draw: bool,
    ) -> Result<CaptureUpdate> {
        if !draw {
            self.drawn_fresh = false;
        } else if !self.drawn_fresh
            && let Some(base) = self.last.clone()
        {
            let drawn = self.draw_pointer(&base, Instant::now(), pool)?;
            self.drawn_fresh = true;
            return Ok(CaptureUpdate {
                drawn: Some(drawn),
                ..Default::default()
            });
        }
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res: Option<IDXGIResource> = None;
        if let Err(e) = unsafe {
            self.dup
                .AcquireNextFrame(timeout.as_millis() as u32, &mut info, &mut res)
        } {
            if e.code() == DXGI_ERROR_WAIT_TIMEOUT {
                return Ok(CaptureUpdate::default());
            }
            return Err(anyhow!("AcquireNextFrame: {e}"));
        }
        let mut frame_guard = FrameGuard {
            dup: Some(self.dup.clone()),
            res,
        };
        let mut update = CaptureUpdate::default();

        let mut pointer_changed = false;
        if self.virtual_screen {
            let visibility = software_cursor(&self.desktop);
            pointer_changed = self.pointer.visible || visibility != self.cursor_visibility;
            self.hw_cursor = false;
            self.pointer.visible = false;
            self.cursor_visibility = visibility;
            update.cursor_visibility = Some(visibility);
            update.cursor_here = Some(visibility != CursorVisibility::Shown);
        } else {
            if info.LastMouseUpdateTime != 0 {
                self.hw_cursor = info.PointerPosition.Visible.as_bool();
                let pos = (
                    info.PointerPosition.Position.x,
                    info.PointerPosition.Position.y,
                );
                pointer_changed = self.hw_cursor != self.pointer.visible
                    || (self.hw_cursor && pos != self.pointer.pos);
                self.pointer.visible = self.hw_cursor;
                self.pointer.pos = pos;
            }
            if info.LastMouseUpdateTime != 0 || !self.hw_cursor {
                let visibility = if self.hw_cursor {
                    CursorVisibility::Shown
                } else {
                    software_cursor(&self.desktop)
                };
                self.cursor_visibility = visibility;
                update.cursor_visibility = Some(visibility);
                update.cursor_here = Some(self.hw_cursor || visibility != CursorVisibility::Shown);
            }
        }
        if info.PointerShapeBufferSize > 0 {
            update.cursor_shape = self.pointer_shape(info.PointerShapeBufferSize);
            pointer_changed = true;
        }

        let copied = if info.LastPresentTime == 0 && !self.first {
            Ok(None)
        } else {
            frame_guard
                .res
                .take()
                .ok_or_else(|| anyhow!("desktop resource is null"))
                .and_then(|r| Ok(r.cast::<ID3D11Texture2D>()?))
                .and_then(|tex| self.copy(&tex, pool))
                .map(Some)
        };
        frame_guard.res = None;
        if let Some(dup) = frame_guard.dup.take() {
            unsafe { dup.ReleaseFrame() }.map_err(|e| anyhow!("ReleaseFrame: {e}"))?;
        }
        let Some(copied) = copied? else {
            if draw
                && (pointer_changed || !self.drawn_fresh)
                && let Some(base) = self.last.clone()
            {
                update.drawn = Some(self.draw_pointer(&base, Instant::now(), pool)?);
                self.drawn_fresh = true;
            }
            return Ok(update);
        };
        self.first = false;

        let mut frame = match copied {
            Copied::Gpu(frame) => frame,
            Copied::Staging(staging, w, h) => {
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                unsafe {
                    self.ctx
                        .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                }
                .context("Map")?;
                let _unmap = UnmapGuard(&self.ctx, &staging);
                let (fw, fh) = self.rotation.rotated_size(w, h);
                let mut frame = pool.checkout(fw, fh);
                let f = Arc::get_mut(&mut frame).expect("unique frame");
                unsafe { copy_mapped(&mapped, w, h, self.rotation, f.pixels_mut()) }?;
                frame
            }
        };
        if let Some(t) = crate::host::clock::from_qpc(info.LastPresentTime) {
            Arc::get_mut(&mut frame).expect("unique frame").captured = t;
        }
        pool.keep(&frame);
        self.last = Some(frame.clone());
        if draw {
            update.drawn = Some(self.draw_pointer(&frame, frame.captured, pool)?);
            self.drawn_fresh = true;
        }
        update.frame = Some(frame);
        Ok(update)
    }
}

impl DxgiCapturer {
    fn draw_pointer(
        &mut self,
        base: &Arc<Frame>,
        captured: Instant,
        pool: &mut FramePool,
    ) -> Result<Arc<Frame>> {
        let p = &self.pointer;
        let (w, h) = (base.width, base.height);
        let Some(bitmap) = p.bitmap.clone().filter(|b| p.visible && b.valid()) else {
            return Ok(base.clone());
        };
        let Some(rect) = overlay::bounds(&bitmap, p.pos, (w, h)) else {
            return Ok(base.clone());
        };
        let pos = p.pos;
        let mut frame = match &base.gpu {
            Some(g) => draw_on_gpu(&mut self.pointer_staging, g, &bitmap, pos, rect, pool)?,
            None => {
                let mut frame = pool.checkout(w, h);
                let f = Arc::get_mut(&mut frame).expect("unique frame");
                let dst = f.pixels_mut();
                dst.copy_from_slice(base.pixels()?);
                overlay::draw(&bitmap, pos, (w, h), dst, |x, y| {
                    Some((y as usize * w as usize + x as usize) * 4)
                });
                frame
            }
        };
        Arc::get_mut(&mut frame).expect("unique frame").captured = captured;
        pool.keep(&frame);
        Ok(frame)
    }
}

fn draw_on_gpu(
    staging: &mut PointerStaging,
    src: &GpuFrame,
    bitmap: &CursorBitmap,
    pos: (i32, i32),
    (x0, y0, x1, y1): (u32, u32, u32, u32),
    pool: &mut FramePool,
) -> Result<Arc<Frame>> {
    let source = src.source.clone();
    let (tw, th) = src.texture_size();
    let rot = src.rotation;
    let size = rot.rotated_size(tw, th);
    let mut frame = pool.checkout_with(size.0, size.1, |g| g.reusable(&source, tw, th));
    let f = Arc::get_mut(&mut frame).expect("unique frame");
    if f.gpu.is_none() {
        f.gpu = Some(GpuFrame::new(source.clone(), tw, th, rot)?);
    }
    let dst = f.gpu.as_mut().expect("just set");
    dst.rotation = rot;
    let (ax, ay) = rot.texel((x0, y0), size);
    let (bx, by) = rot.texel((x1 - 1, y1 - 1), size);
    let (sx0, sy0) = (ax.min(bx), ay.min(by));
    let (rw, rh) = (ax.max(bx) - sx0 + 1, ay.max(by) - sy0 + 1);
    let region = D3D11_BOX {
        left: sx0,
        top: sy0,
        front: 0,
        right: sx0 + rw,
        bottom: sy0 + rh,
        back: 1,
    };
    let staging = staging.get(&source.device, rw, rh)?;
    let ctx = source.context();
    let mut buf = vec![0u8; rw as usize * rh as usize * 4];
    unsafe {
        ctx.CopyResource(&dst.texture, &src.texture);
        ctx.CopySubresourceRegion(&staging, 0, 0, 0, 0, &src.texture, 0, Some(&region));
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .context("Map")?;
        let _unmap = UnmapGuard(&ctx, &staging);
        let row = rw as usize * 4;
        if mapped.pData.is_null() || (mapped.RowPitch as usize) < row {
            bail!("invalid mapped staging texture");
        }
        for y in 0..rh as usize {
            std::ptr::copy_nonoverlapping(
                (mapped.pData as *const u8).add(y * mapped.RowPitch as usize),
                buf.as_mut_ptr().add(y * row),
                row,
            );
        }
    }
    overlay::draw(bitmap, pos, size, &mut buf, |x, y| {
        let (tx, ty) = rot.texel((x, y), size);
        let (rx, ry) = (tx.checked_sub(sx0)?, ty.checked_sub(sy0)?);
        (rx < rw && ry < rh).then(|| (ry as usize * rw as usize + rx as usize) * 4)
    });
    unsafe {
        ctx.UpdateSubresource(
            &dst.texture,
            0,
            Some(&region),
            buf.as_ptr().cast(),
            rw * 4,
            0,
        );
        ctx.Flush();
    }
    Ok(frame)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rotation {
    None,
    R90,
    R180,
    R270,
}

impl Rotation {
    fn from_dxgi(r: DXGI_MODE_ROTATION) -> Self {
        match r {
            DXGI_MODE_ROTATION_ROTATE90 => Self::R90,
            DXGI_MODE_ROTATION_ROTATE180 => Self::R180,
            DXGI_MODE_ROTATION_ROTATE270 => Self::R270,
            _ => Self::None,
        }
    }

    fn rotated_size(self, w: u32, h: u32) -> (u32, u32) {
        match self {
            Self::R90 | Self::R270 => (h, w),
            Self::None | Self::R180 => (w, h),
        }
    }

    fn texel(self, (x, y): (u32, u32), (dw, dh): (u32, u32)) -> (u32, u32) {
        match self {
            Self::None => (x, y),
            Self::R90 => (y, dw - 1 - x),
            Self::R180 => (dw - 1 - x, dh - 1 - y),
            Self::R270 => (dh - 1 - y, x),
        }
    }
}

fn copy_rotated(src: &[u8], sw: usize, sh: usize, pitch: usize, rot: Rotation, dst: &mut [u8]) {
    let (dw, dh) = match rot {
        Rotation::R90 | Rotation::R270 => (sh, sw),
        Rotation::None | Rotation::R180 => (sw, sh),
    };
    assert!(sw > 0 && sh > 0 && pitch >= sw * 4);
    assert!(src.len() >= pitch * (sh - 1) + sw * 4 && dst.len() >= dw * dh * 4);
    let source = |dx: usize, dy: usize| -> usize {
        let (sx, sy) = match rot {
            Rotation::None => (dx, dy),
            Rotation::R90 => (dy, dw - 1 - dx),
            Rotation::R180 => (sw - 1 - dx, sh - 1 - dy),
            Rotation::R270 => (dh - 1 - dy, dx),
        };
        sy * pitch + sx * 4
    };
    let step: isize = match rot {
        Rotation::None => 4,
        Rotation::R90 => -(pitch as isize),
        Rotation::R180 => -4,
        Rotation::R270 => pitch as isize,
    };
    const TILE: usize = 32;
    for ty in (0..dh).step_by(TILE) {
        for tx in (0..dw).step_by(TILE) {
            let tw = TILE.min(dw - tx);
            for dy in ty..(ty + TILE).min(dh) {
                let mut s = source(tx, dy) as isize;
                let row = &mut dst[(dy * dw + tx) * 4..(dy * dw + tx + tw) * 4];
                for px in row.as_chunks_mut::<4>().0 {
                    let i = s as usize;
                    px.copy_from_slice(&src[i..i + 4]);
                    s += step;
                }
            }
        }
    }
}

impl DxgiCapturer {
    fn pointer_shape(&mut self, size: u32) -> Option<CursorShape> {
        self.shape_buf.resize(size as usize, 0);
        let mut required = 0u32;
        let mut si = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        unsafe {
            self.dup
                .GetFramePointerShape(
                    size,
                    self.shape_buf.as_mut_ptr().cast(),
                    &mut required,
                    &mut si,
                )
                .ok()?;
        }
        self.pointer.bitmap = pointer_bitmap(&self.shape_buf, &si).map(Arc::new);
        convert_pointer(&self.shape_buf, &si)
    }
}

fn pointer_bitmap(buf: &[u8], si: &DXGI_OUTDUPL_POINTER_SHAPE_INFO) -> Option<CursorBitmap> {
    let (w, pitch) = (si.Width as usize, si.Pitch as usize);
    let ty = si.Type as i32;
    let bitmap = if ty == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 {
        let h = si.Height as usize / 2;
        CursorBitmap::Monochrome {
            width: w as u32,
            height: h as u32,
            pitch: pitch as u32,
            bits: buf.get(..pitch * h * 2)?.to_vec(),
        }
    } else {
        let h = si.Height as usize;
        if pitch < w * 4 || buf.len() < pitch * h {
            return None;
        }
        let mut px = Vec::with_capacity(w * h * 4);
        for row in buf.chunks(pitch).take(h) {
            px.extend_from_slice(&row[..w * 4]);
        }
        if ty == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 {
            CursorBitmap::MaskedColor {
                width: w as u32,
                height: h as u32,
                bgrm: px,
            }
        } else {
            for p in px.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
            CursorBitmap::Rgba {
                width: w as u32,
                height: h as u32,
                rgba: px,
            }
        }
    };
    (w > 0 && w <= 256 && bitmap.valid()).then_some(bitmap)
}

fn software_cursor(desktop: &RECT) -> CursorVisibility {
    let mut ci = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetCursorInfo(&mut ci) }.is_err()
        || ci.flags.0 & CURSOR_SHOWING.0 == 0
        || ci.flags.0 & CURSOR_SUPPRESSED.0 != 0
        || ci.hCursor.is_invalid()
    {
        return CursorVisibility::Hidden;
    }
    let p = ci.ptScreenPos;
    if (desktop.left..desktop.right).contains(&p.x) && (desktop.top..desktop.bottom).contains(&p.y)
    {
        CursorVisibility::InFrame
    } else {
        CursorVisibility::Shown
    }
}

fn convert_pointer(buf: &[u8], si: &DXGI_OUTDUPL_POINTER_SHAPE_INFO) -> Option<CursorShape> {
    let (w, pitch) = (si.Width as usize, si.Pitch as usize);
    let ty = si.Type as i32;
    let h = if ty == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 {
        si.Height as usize / 2
    } else {
        si.Height as usize
    };
    if w == 0 || h == 0 || w > 256 || h > 256 {
        return None;
    }
    let mut rgba = vec![0u8; w * h * 4];
    if ty == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 {
        if buf.len() < pitch * h * 2 {
            return None;
        }
        let bit = |row: usize, x: usize| (buf[row * pitch + x / 8] >> (7 - (x % 8))) & 1;
        let mut invert = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                let (and, xor) = (bit(y, x), bit(y + h, x));
                let o = (y * w + x) * 4;
                match (and, xor) {
                    (0, 0) => rgba[o..o + 4].copy_from_slice(&[0, 0, 0, 255]),
                    (0, _) => rgba[o..o + 4].copy_from_slice(&[255, 255, 255, 255]),
                    (_, 0) => {}
                    _ => invert[y * w + x] = true,
                }
            }
        }
        outline_inverted(&mut rgba, &invert, w, h);
    } else {
        if buf.len() < pitch * h {
            return None;
        }
        let masked = ty == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0;
        let mut invert = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                let i = y * pitch + x * 4;
                let (b, g, r, a) = (buf[i], buf[i + 1], buf[i + 2], buf[i + 3]);
                let o = (y * w + x) * 4;
                if masked {
                    if a == 0 {
                        rgba[o..o + 4].copy_from_slice(&[r, g, b, 255]);
                    } else if r | g | b != 0 {
                        invert[y * w + x] = true;
                    }
                } else {
                    rgba[o..o + 4].copy_from_slice(&[r, g, b, a]);
                }
            }
        }
        if masked {
            outline_inverted(&mut rgba, &invert, w, h);
        }
    }
    Some(CursorShape {
        width: w as u16,
        height: h as u16,
        hot_x: si.HotSpot.x.clamp(0, w as i32 - 1) as u16,
        hot_y: si.HotSpot.y.clamp(0, h as i32 - 1) as u16,
        rgba,
    })
}

fn outline_inverted(rgba: &mut [u8], invert: &[bool], w: usize, h: usize) {
    for y in 0..h {
        for x in 0..w {
            if !invert[y * w + x] {
                continue;
            }
            let o = (y * w + x) * 4;
            rgba[o..o + 4].copy_from_slice(&[0, 0, 0, 255]);
            for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                    continue;
                }
                let n = ny as usize * w + nx as usize;
                if !invert[n] && rgba[n * 4 + 3] == 0 {
                    rgba[n * 4..n * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: usize, h: usize, pad: usize) -> (Vec<u8>, usize) {
        let pitch = w * 4 + pad;
        let mut v = vec![0xEE; pitch * h];
        for y in 0..h {
            for x in 0..w {
                v[y * pitch + x * 4..][..4].copy_from_slice(&[x as u8, y as u8, 0x5A, 0xFF]);
            }
        }
        (v, pitch)
    }

    fn rotate(
        src: &[u8],
        w: usize,
        h: usize,
        pitch: usize,
        rot: Rotation,
    ) -> (Vec<u8>, usize, usize) {
        let (dw, dh) = rot.rotated_size(w as u32, h as u32);
        let mut dst = vec![0; dw as usize * dh as usize * 4];
        copy_rotated(src, w, h, pitch, rot, &mut dst);
        (dst, dw as usize, dh as usize)
    }

    fn from(img: &[u8], w: usize, x: usize, y: usize) -> (u8, u8) {
        let p = &img[(y * w + x) * 4..][..4];
        (p[0], p[1])
    }

    #[test]
    fn corners() {
        let (w, h) = (3, 2);
        let (src, pitch) = image(w, h, 8);

        let (d, dw, dh) = rotate(&src, w, h, pitch, Rotation::R90);
        assert_eq!((dw, dh), (2, 3));
        assert_eq!(from(&d, dw, 0, 0), (0, 1));
        assert_eq!(from(&d, dw, 1, 0), (0, 0));
        assert_eq!(from(&d, dw, 0, 2), (2, 1));

        let (d, dw, dh) = rotate(&src, w, h, pitch, Rotation::R270);
        assert_eq!((dw, dh), (2, 3));
        assert_eq!(from(&d, dw, 0, 0), (2, 0));
        assert_eq!(from(&d, dw, 1, 2), (0, 1));

        let (d, dw, dh) = rotate(&src, w, h, pitch, Rotation::R180);
        assert_eq!((dw, dh), (3, 2));
        assert_eq!(from(&d, dw, 0, 0), (2, 1));
        assert_eq!(from(&d, dw, 2, 1), (0, 0));

        let (d, ..) = rotate(&src, w, h, pitch, Rotation::None);
        let (tight, _) = image(w, h, 0);
        assert_eq!(d, tight);
    }

    #[test]
    fn round_trip() {
        let (w, h) = (77, 45);
        let (src, pitch) = image(w, h, 12);
        let (tight, _) = image(w, h, 0);

        let (r90, w90, h90) = rotate(&src, w, h, pitch, Rotation::R90);
        let (back, ..) = rotate(&r90, w90, h90, w90 * 4, Rotation::R270);
        assert_eq!(back, tight);

        let (twice, ..) = rotate(&r90, w90, h90, w90 * 4, Rotation::R90);
        let (r180, ..) = rotate(&src, w, h, pitch, Rotation::R180);
        assert_eq!(twice, r180);
    }

    #[test]
    fn gpu_frames_read_back_on_demand() {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.unwrap();
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(0) }) else {
            return;
        };
        let Ok((device, ctx, true)) = create_device(&adapter) else {
            println!("no D3D11 video support, skipping");
            return;
        };
        let source = Arc::new(D3dSource::new(device, ctx).unwrap());
        let (w, h) = (77usize, 45usize);
        let (img, _) = image(w, h, 0);
        let mut pool = FramePool::default();
        for rot in [
            Rotation::None,
            Rotation::R90,
            Rotation::R180,
            Rotation::R270,
        ] {
            let (fw, fh) = rot.rotated_size(w as u32, h as u32);
            let mut frame = pool.checkout_with(fw, fh, |g| g.reusable(&source, w as u32, h as u32));
            let f = Arc::get_mut(&mut frame).unwrap();
            if f.gpu.is_none() {
                f.gpu = Some(GpuFrame::new(source.clone(), w as u32, h as u32, rot).unwrap());
            }
            let g = f.gpu.as_mut().unwrap();
            g.rotation = rot;
            unsafe {
                source.ctx.UpdateSubresource(
                    &g.texture,
                    0,
                    None,
                    img.as_ptr().cast(),
                    (w * 4) as u32,
                    0,
                );
            }
            let first = frame.pixels().unwrap().as_ptr();
            let (want, ..) = rotate(&img, w, h, w * 4, rot);
            assert_eq!(frame.pixels().unwrap(), want, "{rot:?}");
            assert_eq!(frame.pixels().unwrap().as_ptr(), first, "read back twice");
            pool.keep(&frame);
        }
        assert_eq!(pool.frames.len(), 1);
    }

    #[test]
    #[ignore]
    fn live_pointer() {
        let mut cap = DxgiCapturer::open(0).unwrap();
        let mut pool = FramePool::default();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut drawn = None;
        while Instant::now() < deadline {
            let u = cap
                .next(Duration::from_millis(100), &mut pool, true)
                .unwrap();
            if u.drawn.is_some() {
                drawn = u.drawn;
            }
            if drawn.is_some() && cap.pointer.visible && cap.pointer.bitmap.is_some() {
                break;
            }
        }
        let (Some(drawn), Some(bitmap)) = (drawn, cap.pointer.bitmap.clone()) else {
            println!("the pointer isn't visible on display 0, skipping");
            return;
        };
        let base = cap.last.clone().unwrap();
        let (w, h) = (base.width, base.height);
        let Some((x0, y0, x1, y1)) = overlay::bounds(&bitmap, cap.pointer.pos, (w, h)) else {
            println!("the pointer is off the picture, skipping");
            return;
        };
        println!(
            "{w}x{h} on the GPU: {}, pointer {:?} at {:?}",
            base.gpu.is_some(),
            bitmap.size(),
            cap.pointer.pos
        );
        let (a, b) = (base.pixels().unwrap(), drawn.pixels().unwrap());
        let mut inside = 0;
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let differs = a[i..i + 3] != b[i..i + 3];
                if (x0..x1).contains(&x) && (y0..y1).contains(&y) {
                    inside += differs as u32;
                } else {
                    assert!(!differs, "({x}, {y}) is outside the pointer");
                }
            }
        }
        println!("{inside} pixels changed under the pointer");
        assert!(inside > 0, "the pointer was drawn");
    }

    #[test]
    fn texel_matches_copy_rotated() {
        let (w, h) = (7usize, 4usize);
        let (src, pitch) = image(w, h, 0);
        for rot in [
            Rotation::None,
            Rotation::R90,
            Rotation::R180,
            Rotation::R270,
        ] {
            let (d, dw, dh) = rotate(&src, w, h, pitch, rot);
            for y in 0..dh {
                for x in 0..dw {
                    let (tx, ty) = rot.texel((x as u32, y as u32), (dw as u32, dh as u32));
                    assert_eq!(
                        from(&d, dw, x, y),
                        (tx as u8, ty as u8),
                        "{rot:?} ({x}, {y})"
                    );
                }
            }
        }
    }

    #[test]
    fn pointer_drawn_on_the_gpu() {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.unwrap();
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(0) }) else {
            return;
        };
        let Ok((device, ctx, true)) = create_device(&adapter) else {
            println!("no D3D11 video support, skipping");
            return;
        };
        let source = Arc::new(D3dSource::new(device, ctx).unwrap());
        let (w, h) = (77usize, 45usize);
        let (img, _) = image(w, h, 0);
        let mut bgrm = Vec::new();
        for i in 0..15 {
            bgrm.extend_from_slice(if i % 2 == 0 {
                &[0xFF, 0xFF, 0xFF, 0xFF]
            } else {
                &[0, 0, 0xFF, 0]
            });
        }
        let cursors = [
            CursorBitmap::Rgba {
                width: 4,
                height: 3,
                rgba: [[255, 255, 255, 128], [255, 0, 0, 255], [0, 0, 0, 0]]
                    .concat()
                    .repeat(4),
            },
            CursorBitmap::MaskedColor {
                width: 5,
                height: 3,
                bgrm,
            },
        ];
        let mut pool = FramePool::default();
        let mut staging = PointerStaging::default();
        for rot in [
            Rotation::None,
            Rotation::R90,
            Rotation::R180,
            Rotation::R270,
        ] {
            let (fw, fh) = rot.rotated_size(w as u32, h as u32);
            let mut gpu = GpuFrame::new(source.clone(), w as u32, h as u32, rot).unwrap();
            gpu.rotation = rot;
            unsafe {
                source.ctx.UpdateSubresource(
                    &gpu.texture,
                    0,
                    None,
                    img.as_ptr().cast(),
                    (w * 4) as u32,
                    0,
                );
            }
            let mut base = Frame::empty(fw, fh);
            base.gpu = Some(gpu.clone());
            let base = Arc::new(base);
            let (user, ..) = rotate(&img, w, h, w * 4, rot);
            for cursor in &cursors {
                for pos in [(10, 20), (-2, -1), (fw as i32 - 3, fh as i32 - 2)] {
                    let rect = overlay::bounds(cursor, pos, (fw, fh)).unwrap();
                    let drawn =
                        draw_on_gpu(&mut staging, &gpu, cursor, pos, rect, &mut pool).unwrap();
                    let mut want = user.clone();
                    overlay::draw(cursor, pos, (fw, fh), &mut want, |x, y| {
                        Some((y as usize * fw as usize + x as usize) * 4)
                    });
                    assert_ne!(want, user, "{rot:?} {pos:?}: the cursor is on the picture");
                    assert_eq!(drawn.pixels().unwrap(), want, "{rot:?} {pos:?}");
                    assert_eq!(
                        Frame::uncached(&base).pixels().unwrap(),
                        user,
                        "the base frame is untouched"
                    );
                }
            }
        }
    }
}
