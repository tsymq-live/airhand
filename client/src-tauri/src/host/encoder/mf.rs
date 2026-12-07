use std::collections::HashSet;
use std::mem::ManuallyDrop;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use airhand_proto::session::{Codec, EncoderInfo};
use anyhow::{Context, Result, anyhow, bail};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, Interface, PWSTR};
use yuvutils_rs::{YuvBiPlanarImageMut, YuvConversionMode, YuvRange, YuvStandardMatrix};

use super::{EncodedFrame, LtrControl, LtrReport, VideoEncoder, annexb_nal_types};
use crate::host::capture::{D3dSource, GpuFrame};
use crate::host::gpu::{ResolvedWindowsGpu, resolved_windows_target};

struct BufferLock<'a>(&'a IMFMediaBuffer);

impl Drop for BufferLock<'_> {
    fn drop(&mut self) {
        let _ = unsafe { self.0.Unlock() };
    }
}

enum Pull {
    Frame(EncodedFrame),
    StreamChanged,
    NeedMoreInput,
}

fn subtype(c: Codec) -> GUID {
    match c {
        Codec::H264 | Codec::Unknown(_) => MFVideoFormat_H264,
        Codec::H265 => MFVideoFormat_HEVC,
        Codec::AV1 => MFVideoFormat_AV1,
    }
}

fn mf_available() -> bool {
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| unsafe {
        LoadLibraryExW(
            windows::core::w!("mfplat.dll"),
            None,
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
        .is_ok()
    })
}

fn ensure_init() -> Result<()> {
    static MF: OnceLock<bool> = OnceLock::new();
    if !mf_available() {
        bail!("Media Foundation (mfplat.dll) is missing");
    }
    crate::host::ensure_com_mta().context("CoInitializeEx")?;
    if *MF.get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE).is_ok() }) {
        Ok(())
    } else {
        bail!("MFStartup failed")
    }
}

fn enum_hardware(codec: Codec) -> Vec<IMFActivate> {
    if ensure_init().is_err() {
        return Vec::new();
    }
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtype(codec),
    };
    let mut pp: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut n = 0u32;
    unsafe {
        if MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            None,
            Some(&output),
            &mut pp,
            &mut n,
        )
        .is_err()
            || pp.is_null()
        {
            return Vec::new();
        }
        let list = std::slice::from_raw_parts_mut(pp, n as usize)
            .iter_mut()
            .filter_map(Option::take)
            .collect();
        CoTaskMemFree(Some(pp as *const _));
        list
    }
}

pub(crate) fn encoder_luids() -> (HashSet<u64>, bool) {
    let mut luids = HashSet::new();
    let mut any_without_luid = false;
    for codec in [Codec::H264, Codec::H265, Codec::AV1] {
        for activate in enum_hardware(codec) {
            match unsafe { activate.GetUINT64(&MFT_ENUM_ADAPTER_LUID) } {
                Ok(luid) => {
                    luids.insert(luid);
                }
                Err(_) => {
                    any_without_luid = true;
                }
            }
        }
    }
    (luids, any_without_luid)
}

/// Windows 被标记成了 Windows To Go：`HKLM\SYSTEM\CurrentControlSet\Control` 的 `PortableOperatingSystem` 不为 0。
/// mfplat 这时一个硬件编码器也不列出来（只读注册表，不碰 Media Foundation）
pub fn windows_to_go() -> bool {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
    let mut value = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            windows::core::w!(r"SYSTEM\CurrentControlSet\Control"),
            windows::core::w!("PortableOperatingSystem"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut len),
        )
    };
    r.is_ok() && value != 0
}

fn vendor_keyword(vendor_id: u32) -> &'static [&'static str] {
    match vendor_id {
        0x10de => &["nvidia", "nvenc"],
        0x8086 => &["intel", "quick sync", "qsv"],
        0x1002 => &["amd", "amf", "radeon"],
        0x5143 => &["qualcomm"],
        _ => &[],
    }
}

fn filter_activates(
    activates: Vec<IMFActivate>,
    target_luid: Option<u64>,
    target_vendor: Option<u32>,
) -> Vec<IMFActivate> {
    if target_luid.is_none() && target_vendor.is_none() {
        return activates;
    }
    let mut luid_matches = Vec::new();
    let mut without_luid = Vec::new();
    for a in activates {
        match unsafe { a.GetUINT64(&MFT_ENUM_ADAPTER_LUID) } {
            Ok(luid) => {
                if target_luid == Some(luid) {
                    luid_matches.push(a);
                }
            }
            Err(_) => without_luid.push(a),
        }
    }
    if !luid_matches.is_empty() {
        return luid_matches;
    }
    let Some(vendor_id) = target_vendor else {
        return Vec::new();
    };
    let keywords = vendor_keyword(vendor_id);
    if keywords.is_empty() {
        return Vec::new();
    }
    without_luid
        .into_iter()
        .filter(|a| {
            let name = friendly_name(a).to_ascii_lowercase();
            keywords.iter().any(|kw| name.contains(kw))
        })
        .collect()
}

const PROBE_DIM: u32 = 256;
const NORMAL_ENCODE_TIMEOUT: Duration = Duration::from_millis(1_500);
const PROBE_ENCODE_TIMEOUT: Duration = Duration::from_millis(1_000);
#[cfg(not(test))]
const PROBE_CHILD_TIMEOUT: Duration = Duration::from_millis(2_500);
#[cfg(not(test))]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn probe_codec_in_process(
    codec: Codec,
    target_luid: Option<u64>,
    target_vendor: Option<u32>,
) -> Result<String> {
    ensure_init()?;
    let mut last_err = anyhow!("no hardware encoder available");
    for activate in filter_activates(enum_hardware(codec), target_luid, target_vendor) {
        let name = friendly_name(&activate);
        match unsafe {
            MfEncoder::open(
                activate.clone(),
                &name,
                codec,
                PROBE_DIM,
                PROBE_DIM,
                30,
                2000,
                None,
                None,
                false,
                PROBE_ENCODE_TIMEOUT,
            )
        } {
            Ok(enc) => {
                drop(enc);
                return Ok(name);
            }
            Err(e) => {
                unsafe {
                    let _ = activate.ShutdownObject();
                }
                last_err = e.context(name);
            }
        }
    }
    Err(last_err)
}

pub fn probe_cli(args: &[String]) -> i32 {
    use std::io::Write as _;
    crate::host::capture::ignore_gpu_preference();
    let (codec, target_luid, target_vendor) = match super::parse_probe_args(args) {
        Ok(parsed) => parsed,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let Some(token) = super::codec_probe_token(codec) else {
        eprintln!("unsupported probe codec: {codec:?}");
        return 2;
    };
    match probe_codec_in_process(codec, target_luid, target_vendor) {
        Ok(name) => {
            println!("OK {token}");
            let _ = std::io::stdout().flush();
            eprintln!("probed {token}: {name}");
            0
        }
        Err(e) => {
            eprintln!("probe {token} failed: {e:#}");
            1
        }
    }
}

pub fn has_hardware(codec: Codec) -> bool {
    let (target_luid, target_vendor) = match resolved_windows_target() {
        ResolvedWindowsGpu::Software => return false,
        ResolvedWindowsGpu::Auto => (None, None),
        ResolvedWindowsGpu::Target(t) => (Some(t.luid), Some(t.vendor_id)),
    };
    if filter_activates(enum_hardware(codec), target_luid, target_vendor).is_empty() {
        return false;
    }
    #[cfg(test)]
    {
        match probe_codec_in_process(codec, target_luid, target_vendor) {
            Ok(name) => {
                tracing::info!(?codec, encoder = %name, "Windows hardware encoder verified");
                true
            }
            Err(e) => {
                tracing::warn!(?codec, "Windows hardware encoder probe failed: {e:#}");
                false
            }
        }
    }
    #[cfg(not(test))]
    {
        use std::os::windows::process::CommandExt as _;
        let Some(token) = super::codec_probe_token(codec) else {
            return false;
        };
        let Ok(exe) = std::env::current_exe() else {
            return probe_codec_in_process(codec, target_luid, target_vendor).is_ok();
        };
        let mut cmd = std::process::Command::new(exe);
        cmd.args([super::PROBE_ARG, token]);
        if let Some(luid) = target_luid {
            cmd.args(["--luid", &format!("{luid:016x}")]);
        }
        if let Some(vendor) = target_vendor {
            cmd.args(["--vendor", &format!("{vendor:04x}")]);
        }
        cmd.creation_flags(CREATE_NO_WINDOW);
        match super::run_probe_command(cmd, PROBE_CHILD_TIMEOUT) {
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                let ok = out.status.success() && super::parse_probe_output(&stdout, codec);
                if ok {
                    tracing::info!(
                        ?codec,
                        detail = %stderr.trim(),
                        "Windows hardware encoder verified in probe subprocess"
                    );
                } else {
                    tracing::warn!(
                        ?codec,
                        status = %out.status,
                        detail = %stderr.trim(),
                        "Windows hardware encoder rejected by probe subprocess"
                    );
                }
                ok
            }
            Err(e) => {
                tracing::warn!(
                    ?codec,
                    "Windows hardware encoder probe subprocess failed: {e:#}"
                );
                false
            }
        }
    }
}

fn friendly_name(a: &IMFActivate) -> String {
    unsafe {
        let mut p = PWSTR::null();
        let mut len = 0u32;
        if a.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut p, &mut len)
            .is_ok()
            && !p.is_null()
        {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            return s;
        }
    }
    "Media Foundation encoder".into()
}

fn ltr_trusted(codec: Codec, name: &str) -> bool {
    match codec {
        Codec::H264 => true,
        Codec::AV1 => name.contains("NVIDIA"),
        Codec::H265 | Codec::Unknown(_) => false,
    }
}

fn pack(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | lo as u64
}

const GPU_TARGETS: usize = 3;

pub(crate) struct GpuInput {
    source: u64,
    manager: IMFDXGIDeviceManager,
    video_device: ID3D11VideoDevice,
    video_ctx: ID3D11VideoContext,
    proc_enum: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    targets: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next: usize,
}

impl GpuInput {
    pub(crate) fn new(g: &GpuFrame, w: u32, h: u32, fps: u8) -> Result<Self> {
        let d3d: &D3dSource = g.d3d();
        let (in_w, in_h) = g.texture_size();
        let degrees = g.rotation_degrees();
        unsafe {
            let video_device: ID3D11VideoDevice = d3d.device().cast()?;
            let video_ctx: ID3D11VideoContext = d3d.context().cast()?;
            let rate = DXGI_RATIONAL {
                Numerator: fps.max(1) as u32,
                Denominator: 1,
            };
            let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: in_w,
                InputHeight: in_h,
                OutputFrameRate: rate,
                OutputWidth: w,
                OutputHeight: h,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_QUALITY,
            };
            let proc_enum = video_device
                .CreateVideoProcessorEnumerator(&desc)
                .context("CreateVideoProcessorEnumerator")?;
            let input = proc_enum.CheckVideoProcessorFormat(DXGI_FORMAT_B8G8R8A8_UNORM)?;
            if input & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32 == 0 {
                bail!("the video processor can't read BGRA");
            }
            let output = proc_enum.CheckVideoProcessorFormat(DXGI_FORMAT_NV12)?;
            if output & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32 == 0 {
                bail!("the video processor can't write NV12");
            }
            if degrees != 0 {
                let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
                proc_enum.GetVideoProcessorCaps(&mut caps)?;
                if caps.FeatureCaps & D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION.0 as u32 == 0 {
                    bail!("the video processor can't rotate");
                }
            }
            let processor = video_device
                .CreateVideoProcessor(&proc_enum, 0)
                .context("CreateVideoProcessor")?;

            let vp = &processor;
            video_ctx.VideoProcessorSetStreamFrameFormat(
                vp,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            video_ctx.VideoProcessorSetStreamAutoProcessingMode(vp, 0, false);
            let (fw, fh) = if degrees % 180 == 90 {
                (in_h, in_w)
            } else {
                (in_w, in_h)
            };
            let (cw, ch) = if super::crop_only((fw, fh), (w, h)) {
                (w, h)
            } else {
                (fw, fh)
            };
            let (cw, ch) = if degrees % 180 == 90 {
                (ch, cw)
            } else {
                (cw, ch)
            };
            let src = RECT {
                left: 0,
                top: 0,
                right: cw as i32,
                bottom: ch as i32,
            };
            let dst = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            video_ctx.VideoProcessorSetStreamSourceRect(vp, 0, true, Some(&src));
            video_ctx.VideoProcessorSetStreamDestRect(vp, 0, true, Some(&dst));
            video_ctx.VideoProcessorSetOutputTargetRect(vp, true, Some(&dst));
            if degrees != 0 {
                let r = match degrees {
                    90 => D3D11_VIDEO_PROCESSOR_ROTATION_90,
                    180 => D3D11_VIDEO_PROCESSOR_ROTATION_180,
                    _ => D3D11_VIDEO_PROCESSOR_ROTATION_270,
                };
                video_ctx.VideoProcessorSetStreamRotation(vp, 0, true, r);
            }
            match video_ctx.cast::<ID3D11VideoContext1>() {
                Ok(c1) => {
                    c1.VideoProcessorSetStreamColorSpace1(
                        vp,
                        0,
                        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                    );
                    c1.VideoProcessorSetOutputColorSpace1(
                        vp,
                        DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                    );
                }
                Err(_) => {
                    let rgb_full = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
                    let bt709_limited = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                        _bitfield: (1 << 2) | (1 << 4),
                    };
                    video_ctx.VideoProcessorSetStreamColorSpace(vp, 0, &rgb_full);
                    video_ctx.VideoProcessorSetOutputColorSpace(vp, &bt709_limited);
                }
            }

            let mut targets = Vec::with_capacity(GPU_TARGETS);
            for _ in 0..GPU_TARGETS {
                let tex = nv12_texture(d3d.device(), w, h)?;
                let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                    },
                };
                let mut view = None;
                video_device
                    .CreateVideoProcessorOutputView(&tex, &proc_enum, &desc, Some(&mut view))
                    .context("CreateVideoProcessorOutputView")?;
                let view = view.ok_or_else(|| anyhow!("the output view is null"))?;
                targets.push((tex, view));
            }

            let mut token = 0u32;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)
                .context("MFCreateDXGIDeviceManager")?;
            let manager = manager.ok_or_else(|| anyhow!("the device manager is null"))?;
            manager
                .ResetDevice(d3d.device(), token)
                .context("IMFDXGIDeviceManager::ResetDevice")?;
            Ok(Self {
                source: g.source(),
                manager,
                video_device,
                video_ctx,
                proc_enum,
                processor,
                targets,
                next: 0,
            })
        }
    }

    pub(crate) fn convert(&mut self, g: &GpuFrame) -> Result<ID3D11Texture2D> {
        if g.source() != self.source {
            bail!("the frame comes from another capture device");
        }
        let (tex, out_view) = &self.targets[self.next];
        self.next = (self.next + 1) % self.targets.len();
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        unsafe {
            let mut in_view = None;
            self.video_device
                .CreateVideoProcessorInputView(
                    g.texture(),
                    &self.proc_enum,
                    &desc,
                    Some(&mut in_view),
                )
                .context("CreateVideoProcessorInputView")?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(in_view),
                ..Default::default()
            };
            let r = self.video_ctx.VideoProcessorBlt(
                &self.processor,
                out_view,
                0,
                std::slice::from_ref(&stream),
            );
            ManuallyDrop::drop(&mut stream.pInputSurface);
            r.context("VideoProcessorBlt")?;
        }
        Ok(tex.clone())
    }
}

fn nv12_texture(device: &ID3D11Device, w: u32, h: u32) -> Result<ID3D11Texture2D> {
    let mut desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut tex = None;
    unsafe {
        if device.CreateTexture2D(&desc, None, Some(&mut tex)).is_err() {
            desc.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;
            device
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .context("CreateTexture2D(NV12)")?;
        }
    }
    tex.ok_or_else(|| anyhow!("the NV12 texture is null"))
}

const LTR_SLOTS: u8 = 2;

pub struct MfEncoder {
    activate: IMFActivate,
    transform: IMFTransform,
    events: Option<IMFMediaEventGenerator>,
    codec_api: Option<ICodecAPI>,
    info: EncoderInfo,
    seq_header: Vec<u8>,
    need_input: u32,
    have_output: u32,
    provides_samples: bool,
    out_size: u32,
    kbps: u32,
    fps: u8,
    epoch: Instant,
    gpu: Option<GpuInput>,
    ltr_slots: u8,
    next_ltr: LtrControl,
    encode_timeout: Duration,
}

impl MfEncoder {
    pub fn new(
        codec: Codec,
        w: u32,
        h: u32,
        fps: u8,
        kbps: u32,
        gpu: Option<&GpuFrame>,
    ) -> Result<Self> {
        ensure_init()?;
        let target = match resolved_windows_target() {
            ResolvedWindowsGpu::Software => {
                bail!("hardware encoding disabled by GPU preference")
            }
            ResolvedWindowsGpu::Auto => None,
            ResolvedWindowsGpu::Target(t) => Some(t),
        };
        let zero_copy_gpu = match (&target, gpu) {
            (Some(t), Some(g)) if g.d3d().luid() != t.luid => {
                tracing::debug!(
                    capture_luid = format_args!("{:016x}", g.d3d().luid()),
                    target_gpu = %t.id,
                    "capture GPU differs from selected encoding GPU, skipping zero-copy"
                );
                None
            }
            (_, g) => g,
        };
        if let Some(g) = zero_copy_gpu {
            match Self::open_any(codec, w, h, fps, kbps, Some(g), target.as_ref()) {
                Ok(e) => return Ok(e),
                Err(e) => {
                    tracing::warn!(
                        ?codec,
                        "GPU zero-copy unavailable, encoding frames from memory: {e:#}"
                    )
                }
            }
        }
        Self::open_any(codec, w, h, fps, kbps, None, target.as_ref())
    }

    fn open_any(
        codec: Codec,
        w: u32,
        h: u32,
        fps: u8,
        kbps: u32,
        gpu: Option<&GpuFrame>,
        target: Option<&crate::host::gpu::WindowsGpuTarget>,
    ) -> Result<Self> {
        let mut last_err = anyhow!("no hardware encoder available");
        let (target_luid, target_vendor) =
            target.map_or((None, None), |t| (Some(t.luid), Some(t.vendor_id)));
        for activate in filter_activates(enum_hardware(codec), target_luid, target_vendor) {
            let name = friendly_name(&activate);
            if let Some(g) = gpu
                && let Ok(luid) = unsafe { activate.GetUINT64(&MFT_ENUM_ADAPTER_LUID) }
                && luid != g.d3d().luid()
            {
                last_err = anyhow!("{name} is on another GPU");
                continue;
            }
            let input = match gpu.map(|g| GpuInput::new(g, w, h, fps)).transpose() {
                Ok(i) => i,
                Err(e) => return Err(e.context("the GPU can't scale and convert the frames")),
            };
            match unsafe {
                Self::open(
                    activate.clone(),
                    &name,
                    codec,
                    w,
                    h,
                    fps,
                    kbps,
                    input,
                    gpu,
                    true,
                    NORMAL_ENCODE_TIMEOUT,
                )
            } {
                Ok(e) => return Ok(e),
                Err(e) => {
                    unsafe {
                        let _ = activate.ShutdownObject();
                    }
                    last_err = e.context(name);
                }
            }
        }
        Err(last_err)
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn open(
        activate: IMFActivate,
        name: &str,
        codec: Codec,
        w: u32,
        h: u32,
        fps: u8,
        kbps: u32,
        gpu: Option<GpuInput>,
        first: Option<&GpuFrame>,
        run_ltr_probe: bool,
        encode_timeout: Duration,
    ) -> Result<Self> {
        let fps = fps.max(1);
        unsafe {
            let transform: IMFTransform = activate.ActivateObject().context("ActivateObject")?;
            let attrs = transform.GetAttributes().context("GetAttributes")?;
            let is_async = attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0;
            if is_async {
                attrs
                    .SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)
                    .context("ASYNC_UNLOCK")?;
            }
            let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            if let Some(input) = &gpu {
                if attrs.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) == 0 {
                    bail!("the encoder can't take Direct3D 11 textures");
                }
                transform
                    .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, input.manager.as_raw() as usize)
                    .context("MFT_MESSAGE_SET_D3D_MANAGER")?;
            }

            let codec_api: Option<ICodecAPI> = transform.cast().ok();
            let bps = kbps.saturating_mul(1000);
            let mut ltr_slots = 0;
            if let Some(api) = &codec_api {
                let set = |k: &GUID, v: VARIANT| api.SetValue(k, &v).is_ok();
                set(&CODECAPI_AVLowLatencyMode, VARIANT::from(true));
                if !set(
                    &CODECAPI_AVEncCommonRateControlMode,
                    VARIANT::from(eAVEncCommonRateControlMode_LowDelayVBR.0 as u32),
                ) {
                    set(
                        &CODECAPI_AVEncCommonRateControlMode,
                        VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
                    );
                }
                set(&CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(bps));
                set(
                    &CODECAPI_AVEncCommonMaxBitRate,
                    VARIANT::from(bps.saturating_mul(3) / 2),
                );
                set(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32));
                set(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(fps as u32 * 600));
                set(&CODECAPI_AVEncCommonQualityVsSpeed, VARIANT::from(60u32));
                ltr_slots = if run_ltr_probe
                    && ltr_trusted(codec, name)
                    && set(
                        &CODECAPI_AVEncVideoLTRBufferControl,
                        VARIANT::from(LTR_SLOTS as u32 | 1 << 16),
                    ) {
                    LTR_SLOTS
                } else {
                    0
                };
                if codec == Codec::H264 {
                    set(&CODECAPI_AVEncH264CABACEnable, VARIANT::from(true));
                }
            }

            let out = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out.SetGUID(&MF_MT_SUBTYPE, &subtype(codec))?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bps)?;
            out.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
            out.SetUINT64(&MF_MT_FRAME_RATE, pack(fps as u32, 1))?;
            out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            match codec {
                Codec::H264 => {
                    out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?
                }
                Codec::H265 => {
                    out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH265VProfile_Main_420_8.0 as u32)?
                }
                Codec::AV1 | Codec::Unknown(_) => {}
            }
            transform
                .SetOutputType(0, &out, 0)
                .context("SetOutputType")?;

            let inp = MFCreateMediaType()?;
            inp.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            inp.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            inp.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
            inp.SetUINT64(&MF_MT_FRAME_RATE, pack(fps as u32, 1))?;
            inp.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            inp.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            inp.SetUINT32(&MF_MT_DEFAULT_STRIDE, w)?;
            transform
                .SetInputType(0, &inp, 0)
                .context("SetInputType(NV12)")?;

            let seq_header = Self::sequence_header(&transform);
            let osi = transform.GetOutputStreamInfo(0)?;
            let provides_samples = osi.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
                    as u32
                != 0;

            transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

            let events = if is_async {
                Some(transform.cast::<IMFMediaEventGenerator>()?)
            } else {
                None
            };
            let mut enc = Self {
                activate,
                transform,
                events,
                codec_api,
                info: EncoderInfo {
                    codec,
                    name: name.to_string(),
                    hardware: true,
                    width: w,
                    height: h,
                    stream: 0,
                },
                seq_header,
                need_input: 0,
                have_output: 0,
                provides_samples,
                out_size: osi.cbSize.max(w * h * 3 / 2),
                kbps,
                fps,
                epoch: Instant::now(),
                gpu,
                ltr_slots: if run_ltr_probe { ltr_slots } else { 0 },
                next_ltr: LtrControl::default(),
                encode_timeout,
            };
            let gpu_first = first.filter(|_| enc.gpu.is_some());
            let black = vec![
                0u8;
                if gpu_first.is_some() {
                    0
                } else {
                    (w * h * 4) as usize
                }
            ];
            let test = |enc: &mut Self, key: bool| match gpu_first {
                Some(g) => enc.encode_gpu(g, key),
                None => enc.encode(&black, key),
            };
            let mut smoke_ok = false;
            for _ in 0..3 {
                if let Some(frame) = test(&mut enc, true).context("test encode failed")?
                    && !frame.data.is_empty()
                    && frame.key
                    && super::is_sync_keyframe_with_headers(codec, &frame.data)
                {
                    smoke_ok = true;
                    break;
                }
            }
            if !smoke_ok {
                bail!("test encode produced no valid keyframe");
            }
            if run_ltr_probe && enc.ltr_slots > 0 {
                let slot = enc.ltr_slots - 1;
                let probe = |enc: &mut Self, ctl| {
                    enc.set_ltr(ctl);
                    test(enc, false).map(|f| f.and_then(|f| f.ltr))
                };
                let marked = probe(
                    &mut enc,
                    LtrControl {
                        mark: Some(slot),
                        recover: None,
                    },
                );
                let used = match &marked {
                    Ok(_) => probe(
                        &mut enc,
                        LtrControl {
                            mark: None,
                            recover: Some(slot),
                        },
                    ),
                    Err(_) => Ok(None),
                };
                let ok = matches!(marked, Ok(Some(r)) if r.marked == Some(slot))
                    && matches!(used, Ok(Some(r)) if r.used == 1 << slot);
                if !ok {
                    tracing::info!(
                        encoder = name,
                        ?marked,
                        ?used,
                        "the encoder doesn't follow long-term reference frame controls, not using them"
                    );
                    enc.ltr_slots = 0;
                }
            }
            Ok(enc)
        }
    }

    unsafe fn sequence_header(t: &IMFTransform) -> Vec<u8> {
        unsafe {
            let Ok(ty) = t.GetOutputCurrentType(0) else {
                return Vec::new();
            };
            let Ok(n) = ty.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) else {
                return Vec::new();
            };
            let mut buf = vec![0u8; n as usize];
            if ty
                .GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut buf, None)
                .is_ok()
            {
                buf
            } else {
                Vec::new()
            }
        }
    }

    fn pump(&mut self, deadline: Instant) -> Result<()> {
        if Instant::now() > deadline {
            bail!("the hardware encoder didn't respond in time");
        }
        let ev = self.events.as_ref().expect("async");
        match unsafe { ev.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
            Ok(e) => {
                let t = unsafe { e.GetType()? } as i32;
                if t == METransformNeedInput.0 {
                    self.need_input += 1;
                } else if t == METransformHaveOutput.0 {
                    self.have_output += 1;
                } else if let Ok(status) = unsafe { e.GetStatus() }
                    && status.is_err()
                {
                    bail!("the hardware encoder reported an error: {status:?}");
                }
                Ok(())
            }
            Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {
                if Instant::now() > deadline {
                    bail!("the hardware encoder didn't respond in time");
                }
                std::thread::sleep(Duration::from_micros(250));
                Ok(())
            }
            Err(e) => Err(anyhow!("GetEvent: {e}")),
        }
    }

    fn sample(&self, buf: &IMFMediaBuffer) -> Result<IMFSample> {
        unsafe {
            let sample = MFCreateSample()?;
            sample.AddBuffer(buf)?;
            let dur = 10_000_000i64 / self.fps.max(1) as i64;
            sample.SetSampleTime(self.epoch.elapsed().as_nanos() as i64 / 100)?;
            sample.SetSampleDuration(dur)?;
            Ok(sample)
        }
    }

    fn texture_input(&self, tex: &ID3D11Texture2D) -> Result<IMFSample> {
        unsafe {
            let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, false)
                .context("MFCreateDXGISurfaceBuffer")?;
            if let Ok(b2) = buf.cast::<IMF2DBuffer>()
                && let Ok(len) = b2.GetContiguousLength()
            {
                buf.SetCurrentLength(len)?;
            }
            self.sample(&buf)
        }
    }

    fn make_input(&self, bgra: &[u8]) -> Result<IMFSample> {
        let (w, h) = (self.info.width, self.info.height);
        let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
        if bgra.len() < expected {
            bail!("input BGRA buffer too small: {} < {expected}", bgra.len());
        }
        let y_len = (w * h) as usize;
        let len = y_len + y_len / 2;
        unsafe {
            let buf = MFCreateMemoryBuffer(len as u32)?;
            let mut ptr = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None)?;
            let lock = BufferLock(&buf);
            if ptr.is_null() {
                bail!("IMFMediaBuffer::Lock returned null pointer");
            }
            let dst = std::slice::from_raw_parts_mut(ptr, len);
            let (y, uv) = dst.split_at_mut(y_len);
            let mut img = YuvBiPlanarImageMut {
                y_plane: yuvutils_rs::BufferStoreMut::Borrowed(y),
                y_stride: w,
                uv_plane: yuvutils_rs::BufferStoreMut::Borrowed(uv),
                uv_stride: w,
                width: w,
                height: h,
            };
            let r = yuvutils_rs::bgra_to_yuv_nv12(
                &mut img,
                bgra,
                w * 4,
                YuvRange::Limited,
                YuvStandardMatrix::Bt709,
                YuvConversionMode::Balanced,
            );
            drop(lock);
            r.map_err(|e| anyhow!("color conversion failed: {e:?}"))?;
            buf.SetCurrentLength(len as u32)?;
            self.sample(&buf)
        }
    }

    fn submit(&mut self, sample: IMFSample, force_key: bool) -> Result<Option<EncodedFrame>> {
        let ltr = std::mem::take(&mut self.next_ltr);
        if let Some(api) = &self.codec_api {
            unsafe {
                if force_key {
                    let _ = api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32));
                } else if self.ltr_slots > 0 {
                    if let Some(i) = ltr.recover
                        && i < 16
                    {
                        api.SetValue(
                            &CODECAPI_AVEncVideoUseLTRFrame,
                            &VARIANT::from(1u32 << i | 1 << 16),
                        )
                        .context("CODECAPI_AVEncVideoUseLTRFrame")?;
                    }
                    if let Some(i) = ltr.mark {
                        api.SetValue(&CODECAPI_AVEncVideoMarkLTRFrame, &VARIANT::from(i as u32))
                            .context("CODECAPI_AVEncVideoMarkLTRFrame")?;
                    }
                }
            }
        }
        if self.events.is_none() {
            unsafe { self.transform.ProcessInput(0, &sample, 0) }.context("ProcessInput")?;
            return match self.pull()? {
                Pull::Frame(f) => Ok(Some(f)),
                Pull::StreamChanged | Pull::NeedMoreInput => Ok(None),
            };
        }

        let deadline = Instant::now() + self.encode_timeout;
        while self.need_input == 0 {
            self.pump(deadline)?;
        }
        unsafe { self.transform.ProcessInput(0, &sample, 0) }.context("ProcessInput")?;
        self.need_input -= 1;
        loop {
            while self.have_output == 0 {
                self.pump(deadline)?;
            }
            self.have_output -= 1;
            match self.pull()? {
                Pull::Frame(f) => return Ok(Some(f)),
                Pull::StreamChanged => continue,
                Pull::NeedMoreInput => return Ok(None),
            }
        }
    }

    fn pull(&mut self) -> Result<Pull> {
        for _ in 0..3 {
            let sample = if self.provides_samples {
                None
            } else {
                unsafe {
                    let s = MFCreateSample()?;
                    s.AddBuffer(&MFCreateMemoryBuffer(self.out_size)?)?;
                    Some(s)
                }
            };
            let mut out = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(sample),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let r = unsafe { self.transform.ProcessOutput(0, &mut out, &mut status) };
            let sample = unsafe { ManuallyDrop::take(&mut out[0].pSample) };
            drop(unsafe { ManuallyDrop::take(&mut out[0].pEvents) });
            match r {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                    return Ok(Pull::NeedMoreInput);
                }
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    unsafe {
                        let ty = self.transform.GetOutputAvailableType(0, 0)?;
                        self.transform.SetOutputType(0, &ty, 0)?;
                        self.seq_header = Self::sequence_header(&self.transform);
                    }
                    if self.events.is_some() {
                        return Ok(Pull::StreamChanged);
                    }
                    continue;
                }
                Err(e) => bail!("ProcessOutput: {e}"),
            }
            let Some(sample) = sample else {
                return Ok(Pull::NeedMoreInput);
            };
            return unsafe { self.read_sample(&sample) }.map(Pull::Frame);
        }
        bail!("the hardware encoder keeps changing its output format")
    }

    unsafe fn read_sample(&mut self, sample: &IMFSample) -> Result<EncodedFrame> {
        unsafe {
            let buf = sample.ConvertToContiguousBuffer()?;
            let mut ptr = std::ptr::null_mut();
            let mut len = 0u32;
            buf.Lock(&mut ptr, None, Some(&mut len))?;
            let lock = BufferLock(&buf);
            let mut data = if len == 0 {
                Vec::new()
            } else {
                if ptr.is_null() {
                    bail!("IMFMediaBuffer::Lock returned null pointer");
                }
                std::slice::from_raw_parts(ptr, len as usize).to_vec()
            };
            drop(lock);
            let clean = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
            let ltr = sample
                .GetUINT32(&MFSampleExtension_LongTermReferenceFrameInfo)
                .ok()
                .map(|v| LtrReport {
                    marked: (v & 0xffff != 0xffff).then_some((v & 0xffff) as u8),
                    used: (v >> 16) as u16,
                });
            let key = match self.info.codec {
                Codec::H264 => clean || annexb_nal_types(&data, false).any(|t| t == 5),
                Codec::H265 => {
                    clean || annexb_nal_types(&data, true).any(|t| (16..=21).contains(&t))
                }
                Codec::AV1 => super::av1_is_key_frame_with_sequence_header(&data),
                Codec::Unknown(_) => clean,
            };
            if key && !self.seq_header.is_empty() {
                let has_ps = match self.info.codec {
                    Codec::H264 => annexb_nal_types(&data, false).any(|t| t == 7),
                    Codec::H265 => {
                        let (mut vps, mut sps, mut pps) = (false, false, false);
                        for t in annexb_nal_types(&data, true) {
                            vps |= t == 32;
                            sps |= t == 33;
                            pps |= t == 34;
                        }
                        vps && sps && pps
                    }
                    Codec::AV1 | Codec::Unknown(_) => true,
                };
                if !has_ps {
                    let mut v = Vec::with_capacity(self.seq_header.len() + data.len());
                    v.extend_from_slice(&self.seq_header);
                    v.extend_from_slice(&data);
                    data = v;
                }
            }
            Ok(EncodedFrame { data, key, ltr })
        }
    }
}

impl VideoEncoder for MfEncoder {
    fn info(&self) -> &EncoderInfo {
        &self.info
    }

    fn ltr_slots(&self) -> u8 {
        self.ltr_slots
    }

    fn set_ltr(&mut self, ctl: LtrControl) {
        self.next_ltr = ctl;
    }

    fn set_bitrate(&mut self, kbps: u32) {
        if kbps == self.kbps {
            return;
        }
        self.kbps = kbps;
        if let Some(api) = &self.codec_api {
            let bps = kbps.saturating_mul(1000);
            unsafe {
                let _ = api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bps));
                let _ = api.SetValue(
                    &CODECAPI_AVEncCommonMaxBitRate,
                    &VARIANT::from(bps.saturating_mul(3) / 2),
                );
            }
        }
    }

    fn encode(&mut self, bgra: &[u8], force_key: bool) -> Result<Option<EncodedFrame>> {
        if self.gpu.is_some() {
            bail!("this encoder takes textures on the GPU");
        }
        let sample = self.make_input(bgra)?;
        self.submit(sample, force_key)
    }

    fn takes_gpu(&self) -> bool {
        self.gpu.is_some()
    }

    fn encode_gpu(&mut self, frame: &GpuFrame, force_key: bool) -> Result<Option<EncodedFrame>> {
        let input = self
            .gpu
            .as_mut()
            .ok_or_else(|| anyhow!("this encoder takes frames in memory"))?;
        let tex = input.convert(frame)?;
        let sample = self.texture_input(&tex)?;
        self.submit(sample, force_key)
    }
}

impl Drop for MfEncoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if let Ok(s) = self.transform.cast::<IMFShutdown>() {
                let _ = s.Shutdown();
            }
            let _ = self.activate.ShutdownObject();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::capture::{Rotation, create_device};
    use std::sync::Arc;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
    };

    fn sources() -> Vec<(String, Arc<D3dSource>)> {
        let mut out = Vec::new();
        unsafe {
            let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
                return out;
            };
            let mut i = 0;
            while let Ok(adapter) = factory.EnumAdapters1(i) {
                i += 1;
                let Ok(desc) = adapter.GetDesc1() else {
                    continue;
                };
                if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                    continue;
                }
                let name = String::from_utf16_lossy(&desc.Description)
                    .trim_end_matches('\0')
                    .to_string();
                match create_device(&adapter) {
                    Ok((d, c, true)) => out.push((name, Arc::new(D3dSource::new(d, c).unwrap()))),
                    Ok(_) => println!("{name}: no video support"),
                    Err(e) => println!("{name}: {e:#}"),
                }
            }
        }
        out
    }

    fn two_colors(src: &Arc<D3dSource>, w: u32, h: u32, rotation: Rotation) -> GpuFrame {
        let g = GpuFrame::new(src.clone(), w, h, rotation).unwrap();
        let mut px = vec![0u8; (w * h * 4) as usize];
        for (i, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = i as u32 % w;
            *p = if x < w / 2 {
                [0, 0, 255, 255]
            } else {
                [255, 0, 0, 255]
            };
        }
        unsafe {
            src.context()
                .UpdateSubresource(g.texture(), 0, None, px.as_ptr().cast(), w * 4, 0);
        }
        g
    }

    fn read_nv12(src: &D3dSource, tex: &ID3D11Texture2D, w: u32, h: u32) -> (Vec<u8>, Vec<u8>) {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        unsafe {
            let mut staging = None;
            src.device()
                .CreateTexture2D(&desc, None, Some(&mut staging))
                .unwrap();
            let staging = staging.unwrap();
            let ctx = src.context();
            ctx.CopyResource(&staging, tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut m))
                .unwrap();
            let pitch = m.RowPitch as usize;
            let base = m.pData as *const u8;
            let rows = |offset: usize, n: u32| -> Vec<u8> {
                (0..n as usize)
                    .flat_map(|y| {
                        std::slice::from_raw_parts(base.add(offset + y * pitch), w as usize)
                            .to_vec()
                    })
                    .collect()
            };
            let planes = (rows(0, h), rows(pitch * h as usize, h / 2));
            ctx.Unmap(&staging, 0);
            planes
        }
    }

    #[test]
    fn video_processor_scales_rotates_and_converts() {
        const RED: [u8; 3] = [63, 102, 240];
        const BLUE: [u8; 3] = [32, 240, 118];
        for (name, src) in sources() {
            for (rotation, (w, h)) in [
                (Rotation::None, (128u32, 64u32)),
                (Rotation::R90, (64, 128)),
                (Rotation::R180, (128, 64)),
                (Rotation::R270, (64, 128)),
            ] {
                let g = two_colors(&src, 256, 128, rotation);
                let mut input = match GpuInput::new(&g, w, h, 30) {
                    Ok(i) => i,
                    Err(e) if rotation != Rotation::None => {
                        println!("{name} {rotation:?}: {e:#}");
                        continue;
                    }
                    Err(e) => panic!("{name}: {e:#}"),
                };
                let tex = input.convert(&g).unwrap();
                let (y, uv) = read_nv12(&src, &tex, w, h);
                let at = |x: u32, yy: u32| {
                    let c = ((yy / 2) * w + (x / 2) * 2) as usize;
                    [y[(yy * w + x) as usize], uv[c], uv[c + 1]]
                };
                let (first, second) = match rotation {
                    Rotation::None => ((w / 4, h / 2), (w * 3 / 4, h / 2)),
                    Rotation::R90 => ((w / 2, h / 4), (w / 2, h * 3 / 4)),
                    Rotation::R180 => ((w * 3 / 4, h / 2), (w / 4, h / 2)),
                    Rotation::R270 => ((w / 2, h * 3 / 4), (w / 2, h / 4)),
                };
                let close = |got: [u8; 3], want: [u8; 3]| {
                    got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 3)
                };
                let (red, blue) = (at(first.0, first.1), at(second.0, second.1));
                println!("{name} {rotation:?}: red {red:?} blue {blue:?}");
                assert!(close(red, RED), "{name} {rotation:?}: red is {red:?}");
                assert!(close(blue, BLUE), "{name} {rotation:?}: blue is {blue:?}");
            }
        }
    }

    #[test]
    #[ignore]
    fn ltr_probe() {
        ensure_init().unwrap();
        let (w, h) = (640u32, 360u32);
        let frame = |i: u32| {
            let mut px = vec![0u8; (w * h * 4) as usize];
            for (j, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (x, y) = (j as u32 % w, j as u32 / w);
                *p = [
                    ((x + i * 7) % 256) as u8,
                    ((y + i * 3) % 256) as u8,
                    (x ^ y) as u8,
                    255,
                ];
            }
            px
        };
        for codec in [Codec::H264, Codec::H265, Codec::AV1] {
            for activate in enum_hardware(codec) {
                let name = friendly_name(&activate);
                let mut e = match unsafe {
                    MfEncoder::open(
                        activate.clone(),
                        &name,
                        codec,
                        w,
                        h,
                        30,
                        2000,
                        None,
                        None,
                        true,
                        NORMAL_ENCODE_TIMEOUT,
                    )
                } {
                    Ok(e) => e,
                    Err(err) => {
                        println!("{name} {codec:?}: {err:#}");
                        continue;
                    }
                };
                println!("{name} {codec:?}: ltr_slots {}", e.ltr_slots);
                e.ltr_slots = LTR_SLOTS;
                for i in 0..16u32 {
                    let ctl = match i {
                        5 => LtrControl {
                            mark: Some(1),
                            recover: None,
                        },
                        8 => LtrControl {
                            mark: Some(0),
                            recover: None,
                        },
                        12 => LtrControl {
                            mark: None,
                            recover: Some(1),
                        },
                        _ => LtrControl::default(),
                    };
                    e.set_ltr(ctl);
                    match e.encode(&frame(i), i == 0) {
                        Ok(Some(f)) => println!(
                            "  {i}: key {} {} bytes {:?} ctl {ctl:?}",
                            f.key,
                            f.data.len(),
                            f.ltr
                        ),
                        Ok(None) => println!("  {i}: none"),
                        Err(err) => println!("  {i}: {err:#}"),
                    }
                }
            }
        }
    }

    fn ffmpeg_md5(codec: Codec, stream: &[u8], tag: &str) -> Option<Vec<String>> {
        let path = std::env::temp_dir().join(format!("airhand-{}-{tag}.bin", std::process::id()));
        std::fs::write(&path, stream).unwrap();
        let format = match codec {
            Codec::H265 => "hevc",
            Codec::AV1 => "obu",
            _ => "h264",
        };
        let strict: &[&str] = if codec == Codec::H265 {
            &[]
        } else {
            &["-err_detect", "explode"]
        };
        let out = std::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error"])
            .args(strict)
            .args(["-f", format, "-i"])
            .arg(&path)
            .args(["-f", "framemd5", "-"])
            .output();
        let _ = std::fs::remove_file(&path);
        let out = out.ok()?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "ffmpeg ({tag}): {stderr}");
        if !stderr.is_empty() {
            println!("  ffmpeg ({codec:?} {tag}): {}", stderr.trim());
        }
        assert!(
            strict.is_empty() || stderr.is_empty(),
            "ffmpeg ({tag}): {stderr}"
        );
        let text = String::from_utf8(out.stdout).unwrap();
        Some(
            text.lines()
                .filter(|l| !l.starts_with('#'))
                .filter_map(|l| l.rsplit(',').next().map(|m| m.trim().to_string()))
                .collect(),
        )
    }

    #[test]
    fn ltr_recovery_decodes_without_the_lost_frames() {
        ensure_init().unwrap();
        let (w, h) = (640u32, 360u32);
        let picture = |i: u32| {
            let mut px = vec![0u8; (w * h * 4) as usize];
            for (j, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (x, y) = (j as u32 % w, j as u32 / w);
                *p = [
                    ((x + i * 9) % 256) as u8,
                    ((y + i * 5) % 256) as u8,
                    ((x ^ y) + i) as u8,
                    255,
                ];
            }
            px
        };
        let mut tested = 0;
        let encoders = [Codec::H264, Codec::H265, Codec::AV1]
            .into_iter()
            .flat_map(|c| enum_hardware(c).into_iter().map(move |a| (c, a)));
        for (codec, activate) in encoders {
            let name = format!("{} ({codec:?})", friendly_name(&activate));
            let Ok(mut e) = (unsafe {
                MfEncoder::open(
                    activate.clone(),
                    &name,
                    codec,
                    w,
                    h,
                    30,
                    3000,
                    None,
                    None,
                    true,
                    NORMAL_ENCODE_TIMEOUT,
                )
            }) else {
                continue;
            };
            if e.ltr_slots() == 0 {
                println!("{name}: no long-term reference frames");
                continue;
            }
            let mut frames = Vec::new();
            for i in 0..15u32 {
                let ctl = match i {
                    6 => LtrControl {
                        mark: Some(1),
                        recover: None,
                    },
                    10 => LtrControl {
                        mark: None,
                        recover: Some(1),
                    },
                    _ => LtrControl::default(),
                };
                e.set_ltr(ctl);
                let f = e.encode(&picture(i), i == 0).unwrap().expect("no output");
                assert_eq!(f.key, i == 0, "{name}: frame {i}");
                if i == 6 {
                    assert_eq!(f.ltr.unwrap().marked, Some(1), "{name}");
                }
                if i == 10 {
                    assert_eq!(f.ltr.unwrap().used, 0b10, "{name}");
                }
                frames.push(f.data);
            }
            let stream = |skip: &[usize]| -> Vec<u8> {
                let kept = frames.iter().enumerate().filter(|(i, _)| !skip.contains(i));
                kept.flat_map(|(_, f)| f.clone()).collect()
            };
            let (Some(all), Some(lossy)) = (
                ffmpeg_md5(codec, &stream(&[]), "full"),
                ffmpeg_md5(codec, &stream(&[7, 8, 9]), "lossy"),
            ) else {
                println!("{name}: ffmpeg isn't installed, not decoding");
                continue;
            };
            assert_eq!((all.len(), lossy.len()), (15, 12), "{name}");
            assert_eq!(all[..7], lossy[..7], "{name}");
            assert_eq!(
                all[10..],
                lossy[7..],
                "{name}: the frames after the recovery decode differently without frames 7-9"
            );
            println!("{name}: recovered from a long-term reference frame");
            tested += 1;
        }
        println!("{tested} encoders decoded");
    }

    #[test]
    fn gpu_zero_copy_on_every_adapter() {
        let mut any = false;
        for (name, src) in sources() {
            for codec in [Codec::H264, Codec::H265, Codec::AV1] {
                let g = two_colors(&src, 1920, 1080, Rotation::None);
                let mut e = match MfEncoder::open_any(codec, 1280, 720, 30, 4000, Some(&g)) {
                    Ok(e) => e,
                    Err(e) => {
                        println!("{name} {codec:?}: {e:#}");
                        continue;
                    }
                };
                assert!(e.takes_gpu());
                any |= codec == Codec::H264;
                let mut sizes = Vec::new();
                for i in 0..6 {
                    let t = Instant::now();
                    let f = e
                        .encode_gpu(&g, i == 0 || i == 4)
                        .unwrap()
                        .expect("no output");
                    assert!(!f.data.is_empty());
                    if i == 0 || i == 4 {
                        assert!(f.key, "{name} {codec:?}: frame {i} isn't a keyframe");
                    }
                    sizes.push((f.data.len(), t.elapsed()));
                }
                assert!(e.encode(&[0; 1280 * 720 * 4], false).is_err());
                println!("{name} {codec:?}: {} {sizes:?}", e.info.name);
            }
        }
        let hw = has_hardware(Codec::H264);
        assert!(
            any || !hw,
            "there's a hardware H.264 encoder but GPU zero-copy didn't work"
        );
    }
}
