use windows::Win32::Foundation::RECT;
use std::collections::HashSet;
use std::mem::ManuallyDrop;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use airhand_proto::session::{Codec, EncoderInfo};
use anyhow::{Context, Result, anyhow, bail, ensure};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter1, IDXGIFactory1,
};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, Interface, PWSTR};
use yuvutils_rs::{YuvBiPlanarImageMut, YuvConversionMode, YuvRange, YuvStandardMatrix};

use super::{
    AsyncWaitAction, EncodedFrame, LtrControl, LtrReport, ProbeOutcome, VideoEncoder,
    annexb_nal_types, decide_async_wait, extract_parameter_sets,
};
use crate::host::capture::{D3dSource, GpuFrame, Rotation, adapter1_luid, create_device};
use crate::host::gpu::{ResolvedWindowsGpu, resolved_windows_target};

/// Media Foundation 的 H.264 恒定码率编码器会在静止画面下用一串 `0x00` 把帧填到平均码率。
/// 这些 Annex-B 末尾多余的填充字节可以安全裁掉（最多保留两个零，兼容尾部零值语法元素），
/// 其余帧尾填充不复制、不计入补画质的大小，也不发给控制端。
fn without_cbr_padding(codec: Codec, data: &[u8]) -> &[u8] {
    if codec != Codec::H264 || !matches!(data, [0, 0, 1, ..] | [0, 0, 0, 1, ..]) {
        return data;
    }
    let zeros = data.iter().rev().take_while(|&&b| b == 0).count();
    &data[..data.len() - zeros.saturating_sub(2)]
}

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
        Codec::H264 | Codec::Riv | Codec::Unknown(_) => MFVideoFormat_H264,
        Codec::H265 => MFVideoFormat_HEVC,
        Codec::AV1 | Codec::AV1High => MFVideoFormat_AV1,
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
    enum_mfts(codec, None).unwrap_or_default()
}

/// `MFTEnumEx` 列的是整机的编码器，返回的 IMFActivate 不一定带显卡的 LUID。
/// 要找某一块卡上的编码器，按 `MFTEnum2` 的约定把 LUID 当作 8 字节的 blob 传进去。
fn enum_mfts(codec: Codec, luid: Option<u64>) -> Result<Vec<IMFActivate>> {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

    ensure!(!matches!(codec, Codec::AV1High | Codec::Riv), "MFT input is NV12, not 4:4:4");
    ensure_init()?;
    let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtype(codec),
    };
    let mut pp: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut n = 0u32;
    unsafe {
        if let Some(luid) = luid {
            // 早期的 Windows 10 没有这个入口，延迟加载前先检查（同 mf_available）。
            let module = GetModuleHandleW(windows::core::w!("mfplat.dll"))?;
            ensure!(
                GetProcAddress(module, windows::core::s!("MFTEnum2")).is_some(),
                "MFTEnum2 is unavailable"
            );
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.context("MFCreateAttributes returned null")?;
            attrs.SetBlob(&MFT_ENUM_ADAPTER_LUID, &luid.to_le_bytes())?;
            MFTEnum2(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                None,
                Some(&output),
                &attrs,
                &mut pp,
                &mut n,
            )?;
        } else {
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                None,
                Some(&output),
                &mut pp,
                &mut n,
            )?;
        }
        if pp.is_null() {
            return Ok(Vec::new());
        }
        let list = std::slice::from_raw_parts_mut(pp, n as usize)
            .iter_mut()
            .filter_map(Option::take)
            .collect();
        CoTaskMemFree(Some(pp as *const _));
        Ok(list)
    }
}

/// 虚拟显示器选卡时用。驱动可能给不支持 AV1 编码的卡也注册 AV1 MFT（实测 Intel UHD），
/// 用这块卡自己的 D3D11 纹理跑一次冒烟测试，不回退到内存或别的显卡。
pub(crate) fn probe_adapter(adapter: &IDXGIAdapter1, codec: Codec) -> Result<bool> {
    let desc = unsafe { adapter.GetDesc1() }.context("IDXGIAdapter1::GetDesc1")?;
    let luid = adapter1_luid(adapter)?;
    if desc.VendorId == 0x10de
        && codec != Codec::AV1
        && super::nvenc::dll_available()
        && super::nvenc::probe_in_process(codec, Some(luid), Some(0x10de)).is_ok()
    {
        return Ok(true);
    }
    if desc.VendorId == 0x1002
        && super::amf::dll_available()
        && super::amf::probe_in_process(codec, Some(luid), Some(0x1002)).is_ok()
    {
        return Ok(true);
    }
    let encoders = enum_mfts(codec, Some(luid))?;
    if encoders.is_empty() {
        return Ok(false);
    }
    let (device, ctx, video) = create_device(adapter)?;
    if !video {
        return Ok(false);
    }
    let source = Arc::new(D3dSource::new(device, ctx)?);
    let frame = GpuFrame::new(source, PROBE_WIDTH, PROBE_HEIGHT, Rotation::None)?;
    let mut last_err = None;
    for activate in encoders {
        let name = friendly_name(&activate);
        let input = match GpuInput::new(&frame, PROBE_WIDTH, PROBE_HEIGHT, 30) {
            Ok(i) => i,
            Err(e) => {
                unsafe {
                    let _ = activate.ShutdownObject();
                }
                return Err(e);
            }
        };
        match unsafe {
            MfEncoder::open(
                activate.clone(),
                &name,
                codec,
                PROBE_WIDTH,
                PROBE_HEIGHT,
                30,
                3000,
                Some(input),
                Some(&frame),
                false,
                PROBE_ENCODE_TIMEOUT,
            )
        } {
            Ok(enc) => {
                drop(enc);
                return Ok(true);
            }
            Err(e) => {
                unsafe {
                    let _ = activate.ShutdownObject();
                }
                last_err = Some(e.context(name));
            }
        }
    }
    if let Some(e) = last_err {
        tracing::debug!(?codec, "adapter MF probe failed: {e:#}");
    }
    Ok(false)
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
/// 这仅影响 Media Foundation（mfplat 这时一个硬件编码器也不列出来，只读注册表、不碰 Media Foundation）；
/// 原生 NVENC / AMF 编码器不走 Media Foundation，不受该标记影响。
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

const PROBE_WIDTH: u32 = 640;
const PROBE_HEIGHT: u32 = 360;
const NORMAL_ENCODE_TIMEOUT: Duration = Duration::from_millis(1_500);
const PROBE_ENCODE_TIMEOUT: Duration = Duration::from_millis(2_000);
#[cfg(not(test))]
const PROBE_CHILD_TIMEOUT: Duration = Duration::from_millis(7_000);
#[cfg(not(test))]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn probe_gpu_frame(
    activate: &IMFActivate,
    target_luid: Option<u64>,
    target_vendor: Option<u32>,
    w: u32,
    h: u32,
) -> Option<GpuFrame> {
    let act_luid = unsafe { activate.GetUINT64(&MFT_ENUM_ADAPTER_LUID).ok() };
    let want_luid = act_luid.or(target_luid);
    unsafe {
        let factory = CreateDXGIFactory1::<IDXGIFactory1>().ok()?;
        let mut i = 0;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(desc) = adapter.GetDesc1() else {
                continue;
            };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let luid =
                ((desc.AdapterLuid.HighPart as u32 as u64) << 32) | desc.AdapterLuid.LowPart as u64;
            if let Some(want) = want_luid {
                if luid != want {
                    continue;
                }
            } else if let Some(vendor) = target_vendor
                && desc.VendorId != vendor
            {
                continue;
            }
            if let Ok((dev, ctx, true)) = create_device(&adapter)
                && let Ok(src) = D3dSource::new(dev, ctx)
                && let Ok(frame) = GpuFrame::new(Arc::new(src), w, h, Rotation::None)
            {
                return Some(frame);
            }
        }
    }
    None
}

fn probe_codec_in_process(
    codec: Codec,
    target_luid: Option<u64>,
    target_vendor: Option<u32>,
) -> Result<String> {
    let mut last_err = anyhow!("no hardware encoder available");
    if target_vendor.is_none_or(|v| v == 0x10de)
        && codec != Codec::AV1
        && super::nvenc::dll_available()
    {
        match super::nvenc::probe_in_process(codec, target_luid, target_vendor) {
            Ok(name) => return Ok(name),
            Err(e) => last_err = e,
        }
    }
    if target_vendor.is_none_or(|v| v == 0x1002) && super::amf::dll_available() {
        match super::amf::probe_in_process(codec, target_luid, target_vendor) {
            Ok(name) => return Ok(name),
            Err(e) => last_err = e,
        }
    }
    if let Err(e) = ensure_init() {
        return Err(last_err.context(format!("MF fallback unavailable: {e:#}")));
    }
    for activate in filter_activates(enum_hardware(codec), target_luid, target_vendor) {
        let name = friendly_name(&activate);
        if let Some(frame) = probe_gpu_frame(
            &activate,
            target_luid,
            target_vendor,
            PROBE_WIDTH,
            PROBE_HEIGHT,
        ) && let Ok(gpu_input) = GpuInput::new(&frame, PROBE_WIDTH, PROBE_HEIGHT, 30)
        {
            match unsafe {
                MfEncoder::open(
                    activate.clone(),
                    &name,
                    codec,
                    PROBE_WIDTH,
                    PROBE_HEIGHT,
                    30,
                    2000,
                    Some(gpu_input),
                    Some(&frame),
                    false,
                    PROBE_ENCODE_TIMEOUT,
                )
            } {
                Ok(enc) => {
                    drop(enc);
                    return Ok(format!("{name} (d3d11)"));
                }
                Err(e) => {
                    unsafe {
                        let _ = activate.ShutdownObject();
                    }
                    last_err = e.context(format!("{name} (d3d11)"));
                }
            }
        }
        match unsafe {
            MfEncoder::open(
                activate.clone(),
                &name,
                codec,
                PROBE_WIDTH,
                PROBE_HEIGHT,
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
                return Ok(format!("{name} (cpu)"));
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

pub(crate) fn probe_hardware(codec: Codec) -> ProbeOutcome {
    let (target_luid, target_vendor) = match resolved_windows_target() {
        ResolvedWindowsGpu::Software => {
            return ProbeOutcome::Unsupported("disabled by GPU preference".into());
        }
        ResolvedWindowsGpu::Auto => (None, None),
        ResolvedWindowsGpu::Target(t) => (Some(t.luid), Some(t.vendor_id)),
    };
    let has_native_candidate = match target_vendor {
        Some(0x10de) => super::nvenc::dll_available() && codec != Codec::AV1,
        Some(0x1002) => super::amf::dll_available(),
        Some(_) => false,
        None => {
            (super::nvenc::dll_available() && codec != Codec::AV1) || super::amf::dll_available()
        }
    };
    if !has_native_candidate
        && filter_activates(enum_hardware(codec), target_luid, target_vendor).is_empty()
    {
        return ProbeOutcome::Unsupported("no hardware encoder available".into());
    }
    #[cfg(test)]
    {
        match probe_codec_in_process(codec, target_luid, target_vendor) {
            Ok(name) => {
                tracing::info!(?codec, encoder = %name, "Windows hardware encoder verified");
                ProbeOutcome::Supported
            }
            Err(e) => {
                let msg = format!("{e:#}");
                tracing::warn!(?codec, "Windows hardware encoder probe failed: {msg}");
                if msg.contains("didn't respond in time") {
                    ProbeOutcome::TimedOut(msg)
                } else {
                    ProbeOutcome::Unsupported(msg)
                }
            }
        }
    }
    #[cfg(not(test))]
    {
        use std::os::windows::process::CommandExt as _;
        let Some(token) = super::codec_probe_token(codec) else {
            return ProbeOutcome::Unsupported("unknown codec token".into());
        };
        let Ok(exe) = std::env::current_exe() else {
            return match probe_codec_in_process(codec, target_luid, target_vendor) {
                Ok(_) => ProbeOutcome::Supported,
                Err(e) => {
                    let msg = format!("{e:#}");
                    if msg.contains("didn't respond in time") {
                        ProbeOutcome::TimedOut(msg)
                    } else {
                        ProbeOutcome::Unsupported(msg)
                    }
                }
            };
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
                let detail = stderr.trim().to_string();
                let ok = out.status.success() && super::parse_probe_output(&stdout, codec);
                if ok {
                    tracing::info!(
                        ?codec,
                        detail = %detail,
                        "Windows hardware encoder verified in probe subprocess"
                    );
                    ProbeOutcome::Supported
                } else {
                    tracing::warn!(
                        ?codec,
                        status = %out.status,
                        detail = %detail,
                        "Windows hardware encoder rejected by probe subprocess"
                    );
                    if detail.contains("didn't respond in time") {
                        ProbeOutcome::TimedOut(detail)
                    } else {
                        ProbeOutcome::Unsupported(if detail.is_empty() {
                            format!("exit status {}", out.status)
                        } else {
                            detail
                        })
                    }
                }
            }
            Err(e) => {
                let msg = format!("{e:#}");
                tracing::warn!(
                    ?codec,
                    "Windows hardware encoder probe subprocess failed: {msg}"
                );
                if msg.contains("timed out") {
                    ProbeOutcome::TimedOut(msg)
                } else {
                    ProbeOutcome::Unsupported(msg)
                }
            }
        }
    }
}

#[cfg(test)]
pub fn has_hardware(codec: Codec) -> bool {
    matches!(probe_hardware(codec), ProbeOutcome::Supported)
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
        Codec::H265 | Codec::AV1High | Codec::Riv | Codec::Unknown(_) => false,
    }
}

fn pack(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | lo as u64
}

pub(crate) struct GpuInput {
    converter: super::d3d11::D3d11Nv12Converter,
    manager: IMFDXGIDeviceManager,
}

impl GpuInput {
    pub(crate) fn new(g: &GpuFrame, w: u32, h: u32, fps: u8) -> Result<Self> {
        let converter = super::d3d11::D3d11Nv12Converter::new(g, w, h, fps)?;
        unsafe {
            let mut token = 0u32;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)
                .context("MFCreateDXGIDeviceManager")?;
            let manager = manager.ok_or_else(|| anyhow!("the device manager is null"))?;
            manager
                .ResetDevice(g.d3d().device(), token)
                .context("IMFDXGIDeviceManager::ResetDevice")?;
            Ok(Self { converter, manager })
        }
    }

    pub(crate) fn convert(&mut self, g: &GpuFrame) -> Result<ID3D11Texture2D> {
        Ok(self.converter.convert(g)?.1)
    }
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
    in_flight: u32,
    produced: bool,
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
        let luid_hint = gpu.map(|g| g.d3d().luid()).or(target_luid);
        let activates = luid_hint
            .and_then(|luid| enum_mfts(codec, Some(luid)).ok())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| {
                filter_activates(enum_hardware(codec), target_luid, target_vendor)
            });
        for activate in activates {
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

    unsafe fn apply_codec_api(
        api: &ICodecAPI,
        codec: Codec,
        name: &str,
        fps: u8,
        bps: u32,
        configure_ltr: bool,
    ) -> u8 {
        unsafe {
            let set = |k: &GUID, v: VARIANT| api.SetValue(k, &v).is_ok();
            set(&CODECAPI_AVLowLatencyMode, VARIANT::from(true));
            for rc in [
                eAVEncCommonRateControlMode_LowDelayVBR,
                eAVEncCommonRateControlMode_CBR,
                eAVEncCommonRateControlMode_UnconstrainedVBR,
            ] {
                if set(
                    &CODECAPI_AVEncCommonRateControlMode,
                    VARIANT::from(rc.0 as u32),
                ) {
                    break;
                }
            }
            set(&CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(bps));
            set(
                &CODECAPI_AVEncCommonMaxBitRate,
                VARIANT::from(bps.saturating_mul(3) / 2),
            );
            set(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32));
            let fps_u32 = fps.max(1) as u32;
            for gop in [fps_u32.saturating_mul(600), 300u32, fps_u32.saturating_mul(2)] {
                if set(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(gop)) {
                    break;
                }
            }
            set(&CODECAPI_AVEncCommonQualityVsSpeed, VARIANT::from(60u32));
            let ltr_slots = if configure_ltr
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
            ltr_slots
        }
    }

    unsafe fn set_bt709_limited(mt: &IMFMediaType) -> windows::core::Result<()> {
        unsafe {
            mt.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            mt.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            mt.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            mt.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            mt.SetUINT32(&MF_MT_VIDEO_CHROMA_SITING, MFVideoChromaSubsampling_MPEG2.0 as u32)?;
            Ok(())
        }
    }

    unsafe fn configure_output_type(
        transform: &IMFTransform,
        codec: Codec,
        w: u32,
        h: u32,
        fps: u8,
        bps: u32,
    ) -> Result<()> {
        unsafe {
            let fps_u32 = fps.max(1) as u32;
            let make = |with_profile: bool, with_color: bool| -> windows::core::Result<IMFMediaType> {
                let out = MFCreateMediaType()?;
                out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                out.SetGUID(&MF_MT_SUBTYPE, &subtype(codec))?;
                out.SetUINT32(&MF_MT_AVG_BITRATE, bps)?;
                out.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
                out.SetUINT64(&MF_MT_FRAME_RATE, pack(fps_u32, 1))?;
                out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
                out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                if with_profile {
                    match codec {
                        Codec::H264 => {
                            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?
                        }
                        Codec::H265 => out.SetUINT32(
                            &MF_MT_MPEG2_PROFILE,
                            eAVEncH265VProfile_Main_420_8.0 as u32,
                        )?,
                        Codec::AV1 | Codec::AV1High | Codec::Riv | Codec::Unknown(_) => {}
                    }
                }
                if with_color {
                    Self::set_bt709_limited(&out)?;
                }
                Ok(out)
            };
            let candidates: &[(bool, bool)] = match codec {
                Codec::H264 | Codec::H265 => {
                    &[(true, true), (true, false), (false, true), (false, false)]
                }
                Codec::AV1 | Codec::AV1High | Codec::Riv | Codec::Unknown(_) => &[(true, true), (true, false)],
            };
            let mut first_err = None;
            for &(with_profile, with_color) in candidates {
                let out = make(with_profile, with_color)?;
                match transform.SetOutputType(0, &out, 0) {
                    Ok(()) => return Ok(()),
                    Err(e) => {
                        if first_err.is_none() {
                            first_err = Some(e);
                        }
                    }
                }
            }
            let want_sub = subtype(codec);
            for idx in 0..32u32 {
                let Ok(avail) = transform.GetOutputAvailableType(0, idx) else {
                    break;
                };
                if avail.GetGUID(&MF_MT_SUBTYPE).ok() != Some(want_sub) {
                    continue;
                }
                let _ = avail.SetUINT32(&MF_MT_AVG_BITRATE, bps);
                let _ = avail.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h));
                let _ = avail.SetUINT64(&MF_MT_FRAME_RATE, pack(fps_u32, 1));
                let _ = avail.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1));
                let _ = avail.SetUINT32(
                    &MF_MT_INTERLACE_MODE,
                    MFVideoInterlace_Progressive.0 as u32,
                );
                if transform.SetOutputType(0, &avail, 0).is_ok() {
                    return Ok(());
                }
            }
            Err(first_err.unwrap()).context("SetOutputType")
        }
    }

    unsafe fn configure_input_type(
        transform: &IMFTransform,
        w: u32,
        h: u32,
        fps: u8,
        is_gpu: bool,
    ) -> Result<()> {
        unsafe {
            let fps_u32 = fps.max(1) as u32;
            let make = |with_stride: bool, with_color: bool| -> windows::core::Result<IMFMediaType> {
                let inp = MFCreateMediaType()?;
                inp.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                inp.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
                inp.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
                inp.SetUINT64(&MF_MT_FRAME_RATE, pack(fps_u32, 1))?;
                inp.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
                inp.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                if with_stride {
                    inp.SetUINT32(&MF_MT_DEFAULT_STRIDE, w)?;
                }
                if with_color {
                    Self::set_bt709_limited(&inp)?;
                }
                Ok(inp)
            };
            let mut last_err = None;
            for with_color in [true, false] {
                for with_stride in [!is_gpu, is_gpu] {
                    let inp = make(with_stride, with_color)?;
                    match transform.SetInputType(0, &inp, 0) {
                        Ok(()) => return Ok(()),
                        Err(e) => {
                            if last_err.is_none() {
                                last_err = Some(e);
                            }
                        }
                    }
                }
            }
            for idx in 0..32u32 {
                let Ok(avail) = transform.GetInputAvailableType(0, idx) else {
                    break;
                };
                if avail.GetGUID(&MF_MT_SUBTYPE).ok() != Some(MFVideoFormat_NV12) {
                    continue;
                }
                let _ = avail.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h));
                let _ = avail.SetUINT64(&MF_MT_FRAME_RATE, pack(fps_u32, 1));
                let _ = avail.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1));
                let _ = avail.SetUINT32(
                    &MF_MT_INTERLACE_MODE,
                    MFVideoInterlace_Progressive.0 as u32,
                );
                if transform.SetInputType(0, &avail, 0).is_ok() {
                    return Ok(());
                }
            }
            Err(last_err.unwrap()).context("SetInputType(NV12)")
        }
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
            let mut ltr_slots = codec_api
                .as_ref()
                .map_or(0, |api| Self::apply_codec_api(api, codec, name, fps, bps, run_ltr_probe));

            Self::configure_output_type(&transform, codec, w, h, fps, bps)?;
            Self::configure_input_type(&transform, w, h, fps, gpu.is_some())?;

            if let Some(api) = &codec_api {
                let post_ltr =
                    Self::apply_codec_api(api, codec, name, fps, bps, run_ltr_probe && ltr_slots == 0);
                if ltr_slots == 0 {
                    ltr_slots = post_ltr;
                }
            }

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
                in_flight: 0,
                produced: false,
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
            for _ in 0..6 {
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
        self.in_flight += 1;
        let grace = if self.produced {
            Duration::from_millis(20)
        } else {
            Duration::from_millis(50)
        };
        let grace_until = (Instant::now() + grace).min(deadline);
        loop {
            match decide_async_wait(
                self.have_output,
                self.need_input,
                self.in_flight,
                Instant::now() >= grace_until,
            ) {
                AsyncWaitAction::PullOutput => {
                    self.have_output -= 1;
                    match self.pull()? {
                        Pull::Frame(f) => {
                            self.in_flight = self.in_flight.saturating_sub(1);
                            self.produced = true;
                            return Ok(Some(f));
                        }
                        Pull::StreamChanged => continue,
                        Pull::NeedMoreInput => return Ok(None),
                    }
                }
                AsyncWaitAction::ReturnNoneForMoreInput => return Ok(None),
                AsyncWaitAction::PumpMore => self.pump(deadline)?,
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
                        let hdr = Self::sequence_header(&self.transform);
                        if !hdr.is_empty() {
                            self.seq_header = hdr;
                        }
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
                let bytes = std::slice::from_raw_parts(ptr, len as usize);
                without_cbr_padding(self.info.codec, bytes).to_vec()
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
                Codec::AV1High | Codec::Riv | Codec::Unknown(_) => clean,
            };
            if let Some(ps) = extract_parameter_sets(self.info.codec, &data) {
                self.seq_header = ps;
            }
            if key && !self.seq_header.is_empty() {
                let has_ps = match self.info.codec {
                    Codec::H264 => {
                        let (mut sps, mut pps) = (false, false);
                        for t in annexb_nal_types(&data, false) {
                            sps |= t == 7;
                            pps |= t == 8;
                        }
                        sps && pps
                    }
                    Codec::H265 => {
                        let (mut vps, mut sps, mut pps) = (false, false, false);
                        for t in annexb_nal_types(&data, true) {
                            vps |= t == 32;
                            sps |= t == 33;
                            pps |= t == 34;
                        }
                        vps && sps && pps
                    }
                    Codec::AV1 | Codec::AV1High | Codec::Riv | Codec::Unknown(_) => true,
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

    #[test]
    fn only_h264_annex_b_tail_padding_is_removed() {
        // 保留帧内的起始码和防竞争字节，也不动只有一两个零的短尾。
        let frame = [0, 0, 0, 1, 9, 0xf0, 0, 0, 1, 0x41, 0x80, 0, 0, 3, 0, 0];
        for data in [&frame[..], &frame[1..]] {
            assert_eq!(without_cbr_padding(Codec::H264, data), data);
            let mut padded = data.to_vec();
            padded.resize(300_000, 0);
            assert_eq!(without_cbr_padding(Codec::H264, &padded), data);
            for codec in [Codec::H265, Codec::AV1] {
                assert_eq!(without_cbr_padding(codec, &padded), padded);
            }
        }
        let other = [0, 0, 0, 5, 0x41, 0x80, 0, 0, 0];
        assert_eq!(without_cbr_padding(Codec::H264, &other), other);
    }

    fn sources() -> Vec<(String, Arc<D3dSource>)> {
        use crate::host::capture::hardware_adapters;
        let mut out = Vec::new();
        for (name, adapter) in hardware_adapters().unwrap_or_default() {
            match create_device(&adapter) {
                Ok((d, c, true)) => out.push((name, Arc::new(D3dSource::new(d, c).unwrap()))),
                Ok(_) => println!("{name}: no video support"),
                Err(e) => println!("{name}: {e:#}"),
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
            Codec::AV1 | Codec::AV1High => "obu",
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

#[cfg(target_arch = "x86_64")]
pub(super) struct VideoBlit {
    /// 只处理这一路采集的画面（见 [`GpuFrame::source`]）
    source: u64,
    video_device: ID3D11VideoDevice,
    video_ctx: ID3D11VideoContext,
    proc_enum: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
}

#[cfg(target_arch = "x86_64")]
impl VideoBlit {
    /// 处理 `g` 这样的画面（同一路采集、同样的尺寸和旋转方向），输出 `w`×`h`。
    /// 显卡的视频处理器不支持需要的格式、旋转时出错
    pub(super) fn new(g: &GpuFrame, w: u32, h: u32, fps: u8, format: DXGI_FORMAT) -> Result<Self> {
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
                // 缩一帧画面在显卡上不到 1 毫秒，要质量好一点的缩放（驱动支持的话）
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_QUALITY,
            };
            let proc_enum = video_device
                .CreateVideoProcessorEnumerator(&desc)
                .context("CreateVideoProcessorEnumerator")?;
            let input = proc_enum.CheckVideoProcessorFormat(DXGI_FORMAT_B8G8R8A8_UNORM)?;
            if input & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32 == 0 {
                bail!("the video processor can't read BGRA");
            }
            let output = proc_enum.CheckVideoProcessorFormat(format)?;
            if output & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32 == 0 {
                bail!("the video processor can't write {format:?}");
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
            // 不要驱动自作主张的"画质增强"（降噪、锐化、肤色……）
            video_ctx.VideoProcessorSetStreamAutoProcessingMode(vp, 0, false);
            // 奇数尺寸多出来的 1 像素裁掉（和内存那条路一样），不为它缩放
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
            // 源矩形是旋转之前的纹理坐标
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
            // 缩放 BGRA 时保留全范围 RGB；转 NV12 时输出 BT.709 有限范围。
            let rgb = format == DXGI_FORMAT_B8G8R8A8_UNORM;
            match video_ctx.cast::<ID3D11VideoContext1>() {
                Ok(c1) => {
                    c1.VideoProcessorSetStreamColorSpace1(
                        vp,
                        0,
                        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                    );
                    c1.VideoProcessorSetOutputColorSpace1(
                        vp,
                        if rgb {
                            DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
                        } else {
                            DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709
                        },
                    );
                }
                Err(_) => {
                    // 位域：Usage(1) RGB_Range(1) YCbCr_Matrix(1) YCbCr_xvYCC(1) Nominal_Range(2)
                    let rgb_full = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
                    let bt709_limited = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                        _bitfield: (1 << 2) | (1 << 4),
                    };
                    video_ctx.VideoProcessorSetStreamColorSpace(vp, 0, &rgb_full);
                    video_ctx.VideoProcessorSetOutputColorSpace(
                        vp,
                        if rgb { &rgb_full } else { &bt709_limited },
                    );
                }
            }

            Ok(Self {
                source: g.source(),
                video_device,
                video_ctx,
                proc_enum,
                processor,
            })
        }
    }

    pub(super) fn output_view(
        &self,
        tex: &ID3D11Texture2D,
    ) -> Result<ID3D11VideoProcessorOutputView> {
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut view = None;
        unsafe {
            self.video_device
                .CreateVideoProcessorOutputView(tex, &self.proc_enum, &desc, Some(&mut view))
                .context("CreateVideoProcessorOutputView")?;
        }
        view.ok_or_else(|| anyhow!("the output view is null"))
    }

    pub(super) fn render(
        &self,
        g: &GpuFrame,
        out_view: &ID3D11VideoProcessorOutputView,
    ) -> Result<()> {
        if g.source() != self.source {
            bail!("the frame comes from another capture device");
        }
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
            // 输入视图很便宜，每帧建一个（帧缓冲池里的纹理会轮流用，不必缓存）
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
        Ok(())
    }
}
