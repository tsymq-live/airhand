#[cfg(windows)]
pub(crate) mod amf;
#[cfg(windows)]
mod d3d11;
#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(windows)]
pub(crate) mod mf;
#[cfg(windows)]
pub(crate) mod nvenc;
#[cfg(any(windows, target_os = "linux"))]
mod av1_high;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
mod riv;
mod software;
#[cfg(target_os = "macos")]
mod vt;

use std::collections::{HashMap, HashSet};
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use airhand_proto::session::{Codec, EncoderInfo, QualitySettings};
use anyhow::{Context, Result, anyhow, bail};
use fast_image_resize as fir;
use tracing::{info, warn};

use super::capture::{Frame, GpuFrame};

const MAX_LONG: u32 = 3840;
const MAX_SHORT: u32 = 2160;
const MIN_SIDE: u32 = 64;

const MIN_STRIPE_ROWS: u32 = 128;

fn resize_threads() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        std::thread::available_parallelism()
            .map_or(1, |n| n.get() / 2)
            .clamp(1, 4)
    })
}

fn resize_striped(
    src: &fir::images::ImageRef,
    (src_w, src_h): (u32, u32),
    dst: &mut [u8],
    (w, h): (u32, u32),
    resizers: &mut [fir::Resizer],
) -> Result<()> {
    let n = (resizers.len() as u32).min(h / MIN_STRIPE_ROWS).max(1);
    let rows = h.div_ceil(n);
    let scale = src_h as f64 / h as f64;
    let job = |r: &mut fir::Resizer, y0: u32, band: &mut [u8]| -> Result<()> {
        let rows = (band.len() / (w as usize * 4)) as u32;
        let mut img = fir::images::Image::from_slice_u8(w, rows, band, fir::PixelType::U8x4)
            .map_err(|e| anyhow!("invalid target image: {e}"))?;
        // 最后一条的 top + height 可能因浮点舍入略大于源图高度。缩放器会拒绝整帧，
        // 所以只在越界时收紧高度，不改变其它条的采样位置。
        let top = y0 as f64 * scale;
        let mut height = rows as f64 * scale;
        if top + height > src_h as f64 {
            height = src_h as f64 - top;
        }
        let opts = fir::ResizeOptions::new()
            .resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::CatmullRom))
            .use_alpha(false)
            .crop(0.0, top, src_w as f64, height);
        r.resize(src, &mut img, &opts).context("scaling failed")
    };
    let job = &job;
    let mut bands = dst
        .chunks_mut((rows * w * 4) as usize)
        .zip(resizers.iter_mut())
        .enumerate();
    let Some((_, (first, first_resizer))) = bands.next() else {
        return Ok(());
    };
    std::thread::scope(|s| {
        let others: Vec<_> = bands
            .map(|(i, (band, r))| {
                s.spawn(move || {
                    super::capture::raise_priority();
                    job(r, i as u32 * rows, band)
                })
            })
            .collect();
        let mine = job(first_resizer, 0, first);
        for t in others {
            t.join()
                .map_err(|_| anyhow!("a scaling thread panicked"))??;
        }
        mine
    })
}

#[derive(Default)]
pub struct EncodedFrame {
    pub data: Vec<u8>,
    pub key: bool,
    pub ltr: Option<LtrReport>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LtrControl {
    pub mark: Option<u8>,
    pub recover: Option<u8>,
}

pub use airhand_link::refs::LtrReport;

pub trait VideoEncoder {
    fn info(&self) -> &EncoderInfo;
    fn set_bitrate(&mut self, kbps: u32);
    fn set_fps(&mut self, _fps: u8) -> bool {
        false
    }
    fn request_refinement(&mut self) -> bool { true }
    fn ltr_slots(&self) -> u8 {
        0
    }
    fn set_ltr(&mut self, _ctl: LtrControl) {}
    fn encode(&mut self, bgra: &[u8], force_key: bool) -> Result<Option<EncodedFrame>>;
    fn takes_gpu(&self) -> bool {
        false
    }
    fn encode_gpu(&mut self, _frame: &GpuFrame, _force_key: bool) -> Result<Option<EncodedFrame>> {
        bail!("this encoder only takes frames in memory")
    }
}

fn crop_only((src_w, src_h): (u32, u32), (w, h): (u32, u32)) -> bool {
    src_w >= w && src_h >= h && src_w - w <= 1 && src_h - h <= 1
}

fn codec_size(codec: Codec, src: (u32, u32), max_short: u16) -> (u32, u32) {
    let (src_w, src_h) = src;
    let (w, h) = target_size(src_w, src_h, max_short);
    if codec == Codec::Riv && h > 2304 {
        return (((w * 2304 / h) & !1).max(MIN_SIDE), 2304);
    }
    let aligned_h = h / 8 * 8;
    if codec != Codec::AV1 || aligned_h == h || crop_only(src, (w, h)) {
        return (w, h);
    }
    // 竖屏也对齐高度而不是短边。按原图比例取最接近的偶数宽度，不超过原来的上限。
    let width = src_w as f64 * aligned_h as f64 / src_h as f64;
    let aligned_w = (width / 2.0).round() as u32 * 2;
    (aligned_w.clamp(MIN_SIDE, w), aligned_h)
}

pub fn target_size(src_w: u32, src_h: u32, max_short: u16) -> (u32, u32) {
    if src_w == 0 || src_h == 0 {
        return (64, 64);
    }
    let (mut w, mut h) = (src_w as f64, src_h as f64);
    let short = w.min(h);
    if max_short > 0 && short > max_short as f64 {
        let f = max_short as f64 / short;
        w *= f;
        h *= f;
    }
    let (max_w, max_h) = if w >= h {
        (MAX_LONG, MAX_SHORT)
    } else {
        (MAX_SHORT, MAX_LONG)
    };
    let f = (max_w as f64 / w).min(max_h as f64 / h).min(1.0);
    w *= f;
    h *= f;
    let even = |v: f64| ((v.round() as u32) & !1).max(64);
    (even(w), even(h))
}

const PROBE_RETRY_DELAY: Duration = Duration::from_secs(30);
const MAX_PROBE_TIMEOUT_RETRIES: u8 = 2;

type ProbedCodecsEntry = (u64, Vec<Codec>, Option<Instant>, u8);

static PROBED: OnceLock<Mutex<Option<ProbedCodecsEntry>>> = OnceLock::new();
static BLACKLIST: OnceLock<Mutex<HashMap<Codec, Instant>>> = OnceLock::new();
static PREWARMED: OnceLock<Mutex<bool>> = OnceLock::new();
static DIAGNOSTICS: OnceLock<Mutex<Vec<(Codec, String)>>> = OnceLock::new();

pub const PROBE_ARG: &str = "--probe-encoders";

fn diagnostics_list() -> &'static Mutex<Vec<(Codec, String)>> {
    DIAGNOSTICS.get_or_init(|| Mutex::new(Vec::new()))
}

fn record_diagnostic(codec: Codec, msg: impl Into<String>) {
    let mut guard = diagnostics_list().lock().unwrap_or_else(|e| e.into_inner());
    let msg = msg.into();
    if let Some((_, existing)) = guard.iter_mut().find(|(c, _)| *c == codec) {
        *existing = msg;
    } else {
        guard.push((codec, msg));
    }
}

pub fn codec_diagnostics() -> Vec<String> {
    let bl: HashSet<Codec> = blacklist_set()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter_map(|(codec, at)| (at.elapsed() < CODEC_COOLDOWN).then_some(*codec))
        .collect();
    diagnostics_list()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(c, msg)| {
            let name = codec_probe_token(*c).unwrap_or("unknown");
            if bl.contains(c) {
                format!("{name}: {msg} (blacklisted)")
            } else {
                format!("{name}: {msg}")
            }
        })
        .collect()
}

const CODEC_COOLDOWN: Duration = Duration::from_secs(15);

pub(super) fn retry_codec(codec: Codec) {
    blacklist_set().lock().unwrap_or_else(|e| e.into_inner()).remove(&codec);
}

fn blacklist_set() -> &'static Mutex<HashMap<Codec, Instant>> {
    BLACKLIST.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn blacklist_codec(codec: Codec) {
    if !matches!(codec, Codec::H265 | Codec::AV1 | Codec::AV1High) {
        return;
    }
    let mut guard = blacklist_set().lock().unwrap_or_else(|e| e.into_inner());
    if guard.insert(codec, Instant::now()).is_none() {
        warn!(?codec, "blacklisting broken codec");
    }
}

pub fn is_codec_blacklisted(codec: Codec) -> bool {
    if !matches!(codec, Codec::H265 | Codec::AV1 | Codec::AV1High) {
        return false;
    }
    blacklist_set()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&codec)
        .is_some_and(|at| at.elapsed() < CODEC_COOLDOWN)
}

#[cfg(test)]
pub(crate) fn clear_blacklist_for_test() {
    blacklist_set()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

pub fn on_gpu_preference_changed() {
    if let Some(cache) = PROBED.get() {
        *cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    if let Some(bl) = BLACKLIST.get() {
        bl.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
    if let Some(diag) = DIAGNOSTICS.get() {
        diag.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
    #[cfg(target_os = "linux")]
    linux::invalidate_probe_cache();
    #[cfg(not(test))]
    prewarm();
}

pub(crate) fn should_retry_probed(retry_at: Option<Instant>, now: Instant, retries: u8) -> bool {
    matches!(retry_at, Some(t) if now >= t && retries < MAX_PROBE_TIMEOUT_RETRIES)
}

pub fn available_codecs() -> Vec<Codec> {
    let cache = PROBED.get_or_init(|| Mutex::new(None));
    let mut cur_gen = super::gpu::generation();
    loop {
        let mut prev_retries = 0u8;
        {
            let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((cached_gen, list, retry_at, retries)) = guard.as_ref()
                && *cached_gen == cur_gen
            {
                if should_retry_probed(*retry_at, Instant::now(), *retries) {
                    prev_retries = *retries + 1;
                } else {
                    return list
                        .iter()
                        .copied()
                        .filter(|c| *c == Codec::H264 || !is_codec_blacklisted(*c))
                        .collect();
                }
            }
        }
        #[allow(unused_mut)]
        let mut list = vec![Codec::H264];
        #[cfg(any(windows, target_os = "linux"))]
        list.push(Codec::AV1High);
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        list.push(Codec::Riv);
        #[allow(unused_mut)]
        let mut had_timeout = false;
        if !super::gpu::is_software() {
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            for c in [Codec::H265, Codec::AV1] {
                match probe_hardware(c) {
                    ProbeOutcome::Supported => {
                        record_diagnostic(c, "supported");
                        list.push(c);
                    }
                    ProbeOutcome::Unsupported(reason) => {
                        record_diagnostic(c, format!("unsupported ({reason})"));
                    }
                    ProbeOutcome::TimedOut(reason) => {
                        had_timeout = true;
                        record_diagnostic(c, format!("timed_out ({reason})"));
                    }
                }
            }
        } else {
            record_diagnostic(Codec::H265, "skipped (software gpu)");
            record_diagnostic(Codec::AV1, "skipped (software gpu)");
        }
        let now_gen = super::gpu::generation();
        if now_gen != cur_gen {
            cur_gen = now_gen;
            continue;
        }
        let retry_at = (had_timeout && prev_retries < MAX_PROBE_TIMEOUT_RETRIES)
            .then(|| Instant::now() + PROBE_RETRY_DELAY);
        info!(
            ?list,
            gpu_gen = cur_gen,
            retry = retry_at.is_some(),
            "available codecs"
        );
        *cache.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((cur_gen, list.clone(), retry_at, prev_retries));
        return list
            .into_iter()
            .filter(|c| *c == Codec::H264 || !is_codec_blacklisted(*c))
            .collect();
    }
}

pub fn prewarm() {
    let busy = PREWARMED.get_or_init(|| Mutex::new(false));
    let mut guard = busy.lock().unwrap_or_else(|e| e.into_inner());
    if *guard {
        return;
    }
    *guard = true;
    drop(guard);
    if std::thread::Builder::new()
        .name("airhand-encoder-probe".into())
        .spawn(|| {
            loop {
                let _ = available_codecs();
                let mut g = PREWARMED
                    .get()
                    .unwrap()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let cached_gen = PROBED.get().and_then(|m| {
                    m.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_ref()
                        .map(|(x, ..)| *x)
                });
                if cached_gen == Some(super::gpu::generation()) {
                    *g = false;
                    break;
                }
            }
        })
        .is_err()
    {
        *PREWARMED
            .get()
            .unwrap()
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = false;
    }
}

pub fn cli() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some(PROBE_ARG) {
        return None;
    }
    #[cfg(windows)]
    {
        Some(mf::probe_cli(&args[1..]))
    }
    #[cfg(not(windows))]
    {
        Some(0)
    }
}

/// Windows 被标记成了 Windows To Go 时 Media Foundation 硬件编码器不可用（见 `mf::windows_to_go`）；
/// 原生 NVENC / AMF 不受影响，具体是否阻塞当前显卡的硬件编码由 `host::gpu::windows_to_go_blocks_hw_encode` 判定。
#[cfg(windows)]
pub fn windows_to_go() -> bool {
    mf::windows_to_go()
}

#[allow(dead_code)]
pub(crate) fn codec_probe_token(codec: Codec) -> Option<&'static str> {
    match codec {
        Codec::H264 => Some("h264"),
        Codec::H265 => Some("h265"),
        Codec::AV1 => Some("av1"),
        Codec::AV1High | Codec::Riv | Codec::Unknown(_) => None,
    }
}

#[allow(dead_code)]
pub(crate) fn codec_from_probe_token(s: &str) -> Option<Codec> {
    match s.trim() {
        "h264" => Some(Codec::H264),
        "h265" | "hevc" => Some(Codec::H265),
        "av1" => Some(Codec::AV1),
        _ => None,
    }
}

#[allow(dead_code)]
pub(crate) fn parse_probe_output(stdout: &str, codec: Codec) -> bool {
    let Some(token) = codec_probe_token(codec) else {
        return false;
    };
    let expected = format!("OK {token}");
    stdout.lines().any(|line| line.trim() == expected)
}

#[allow(dead_code)]
pub(crate) fn parse_probe_args(args: &[String]) -> Result<(Codec, Option<u64>, Option<u32>)> {
    let mut codec: Option<Codec> = None;
    let mut luid: Option<u64> = None;
    let mut vendor: Option<u32> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--luid" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("missing value for --luid"))?;
                let hex = raw.trim().trim_start_matches("0x").trim_start_matches("0X");
                if hex.is_empty() {
                    anyhow::bail!("empty --luid value");
                }
                let parsed = u64::from_str_radix(hex, 16)
                    .map_err(|_| anyhow::anyhow!("invalid --luid hex value: {raw}"))?;
                if luid.replace(parsed).is_some() {
                    anyhow::bail!("duplicate --luid flag");
                }
            }
            "--vendor" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("missing value for --vendor"))?;
                let hex = raw.trim().trim_start_matches("0x").trim_start_matches("0X");
                if hex.is_empty() {
                    anyhow::bail!("empty --vendor value");
                }
                let parsed = u32::from_str_radix(hex, 16)
                    .map_err(|_| anyhow::anyhow!("invalid --vendor hex value: {raw}"))?;
                if vendor.replace(parsed).is_some() {
                    anyhow::bail!("duplicate --vendor flag");
                }
            }
            other if other.starts_with('-') => {
                anyhow::bail!("unknown probe flag: {other}");
            }
            token => {
                let parsed = codec_from_probe_token(token)
                    .ok_or_else(|| anyhow::anyhow!("unknown codec argument: {token}"))?;
                if codec.replace(parsed).is_some() {
                    anyhow::bail!("unexpected extra codec argument: {token}");
                }
            }
        }
        i += 1;
    }
    let codec = codec.ok_or_else(|| anyhow::anyhow!("missing codec argument"))?;
    Ok((codec, luid, vendor))
}

#[allow(dead_code)]
pub(crate) fn run_probe_command(mut cmd: Command, timeout: Duration) -> Result<Output> {
    const MAX_PROBE_OUTPUT: usize = 1024 * 1024;
    fn spawn_drain<R: std::io::Read + Send + 'static>(
        mut reader: R,
    ) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let mut buf = [0u8; 8192];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let remain = MAX_PROBE_OUTPUT.saturating_sub(out.len());
                if remain > 0 {
                    out.extend_from_slice(&buf[..n.min(remain)]);
                }
            }
            out
        })
    }

    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to spawn encoder probe subprocess")?;
    let stdout_rx = child.stdout.take().map(spawn_drain);
    let stderr_rx = child.stderr.take().map(spawn_drain);
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            let stdout = stdout_rx.and_then(|h| h.join().ok()).unwrap_or_default();
            let stderr = stderr_rx.and_then(|h| h.join().ok()).unwrap_or_default();
            return Ok(Output {
                status,
                stdout,
                stderr,
            });
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("encoder probe subprocess timed out after {timeout:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) enum ProbeOutcome {
    Supported,
    Unsupported(String),
    #[cfg_attr(not(windows), allow(dead_code))]
    TimedOut(String),
}

#[cfg(windows)]
fn probe_hardware(codec: Codec) -> ProbeOutcome {
    mf::probe_hardware(codec)
}

#[cfg(target_os = "macos")]
fn probe_hardware(codec: Codec) -> ProbeOutcome {
    if vt::has_hardware(codec) {
        ProbeOutcome::Supported
    } else {
        ProbeOutcome::Unsupported("VideoToolbox unavailable".into())
    }
}

#[cfg(target_os = "linux")]
fn probe_hardware(codec: Codec) -> ProbeOutcome {
    if linux::has_hardware(codec) {
        ProbeOutcome::Supported
    } else {
        ProbeOutcome::Unsupported("hardware probe failed".into())
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn has_hardware(codec: Codec) -> bool {
    !super::gpu::is_software()
        && !is_codec_blacklisted(codec)
        && matches!(probe_hardware(codec), ProbeOutcome::Supported)
}

#[cfg(windows)]
fn hardware_encoder(
    codec: Codec,
    (w, h): (u32, u32),
    fps: u8,
    kbps: u32,
    gpu: Option<&GpuFrame>,
) -> Result<Box<dyn VideoEncoder>> {
    use crate::host::gpu::{ResolvedWindowsGpu, resolved_windows_target};
    match resolved_windows_target() {
        ResolvedWindowsGpu::Software => bail!("hardware encoding disabled by GPU preference"),
        ResolvedWindowsGpu::Target(t) => match t.vendor_id {
            0x10de => {
                if nvenc::dll_available() && codec != Codec::AV1 {
                    match nvenc::NvencEncoder::new(codec, w, h, fps, kbps, gpu) {
                        Ok(enc) => return Ok(Box::new(enc)),
                        Err(e) => warn!(?codec, "NVENC init failed, falling back to MF: {e:#}"),
                    }
                }
            }
            0x1002 => {
                if amf::dll_available() {
                    match amf::AmfEncoder::new(codec, w, h, fps, kbps, gpu) {
                        Ok(enc) => return Ok(Box::new(enc)),
                        Err(e) => warn!(?codec, "AMF init failed, falling back to MF: {e:#}"),
                    }
                }
            }
            _ => {}
        },
        ResolvedWindowsGpu::Auto => {
            let cap_vendor = gpu
                .and_then(|f| d3d11::adapter_vendor_and_luid(f.d3d().device()))
                .map(|(v, _)| v);
            if cap_vendor != Some(0x1002)
                && cap_vendor != Some(0x8086)
                && nvenc::dll_available()
                && codec != Codec::AV1
            {
                match nvenc::NvencEncoder::new(codec, w, h, fps, kbps, gpu) {
                    Ok(enc) => return Ok(Box::new(enc)),
                    Err(e) => warn!(?codec, "NVENC init failed: {e:#}"),
                }
            }
            if cap_vendor != Some(0x8086) && amf::dll_available() {
                match amf::AmfEncoder::new(codec, w, h, fps, kbps, gpu) {
                    Ok(enc) => return Ok(Box::new(enc)),
                    Err(e) => warn!(?codec, "AMF init failed: {e:#}"),
                }
            }
        }
    }
    match mf::MfEncoder::new(codec, w, h, fps, kbps, gpu) {
        Ok(enc) => Ok(Box::new(enc)),
        Err(mf_err) => {
            if nvenc::dll_available()
                && codec != Codec::AV1
                && let Ok(enc) = nvenc::NvencEncoder::new(codec, w, h, fps, kbps, None)
            {
                return Ok(Box::new(enc));
            }
            if amf::dll_available()
                && let Ok(enc) = amf::AmfEncoder::new(codec, w, h, fps, kbps, None)
            {
                return Ok(Box::new(enc));
            }
            Err(mf_err)
        }
    }
}

#[cfg(target_os = "macos")]
fn hardware_encoder(
    codec: Codec,
    (w, h): (u32, u32),
    fps: u8,
    kbps: u32,
    gpu: Option<&GpuFrame>,
) -> Result<Box<dyn VideoEncoder>> {
    Ok(Box::new(vt::VtEncoder::new(codec, w, h, fps, kbps, gpu)?))
}

#[cfg(target_os = "linux")]
fn hardware_encoder(
    codec: Codec,
    (w, h): (u32, u32),
    fps: u8,
    kbps: u32,
    _gpu: Option<&GpuFrame>,
) -> Result<Box<dyn VideoEncoder>> {
    Ok(Box::new(linux::LinuxHwEncoder::new(
        codec, w, h, fps, kbps,
    )?))
}

pub struct Encoder {
    inner: Box<dyn VideoEncoder>,
    resizers: Vec<fir::Resizer>,
    scaled: Vec<u8>,
    src_w: u32,
    src_h: u32,
    fps: u8,
    max_short: u16,
    codec: Codec,
    source: Option<u64>,
    gpu: bool,
    gpu_gen: u64,
    riv_video_mask: u8,
}

impl Encoder {
    pub fn new(
        frame: &Frame,
        s: &QualitySettings,
        kbps: u32,
        allow_hw: bool,
        allow_gpu: bool,
        blacklist_on_fail: bool,
    ) -> Result<Self> {
        let started = std::time::Instant::now();
        let gpu_gen = super::gpu::generation();
        let allow_hw = allow_hw && !super::gpu::is_software();
        let (src_w, src_h) = (frame.width, frame.height);
        let size = |codec| codec_size(codec, (src_w, src_h), s.max_short);
        let gpu = frame.gpu.as_ref().filter(|_| allow_gpu);
        #[allow(unused_mut)]
        let mut inner: Option<Box<dyn VideoEncoder>> = None;

        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        if s.codec == Codec::AV1High && !is_codec_blacklisted(s.codec) {
            #[cfg(any(windows, target_os = "linux"))]
            match av1_high::Av1HighEncoder::new(size(s.codec), s.fps, kbps) {
                Ok(enc) => inner = Some(Box::new(enc)),
                Err(err) => warn!("AV1 High unavailable: {err:#}"),
            }
        }
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        if s.codec == Codec::Riv {
            inner = Some(riv::open(
                size(s.codec), s.fps, kbps, gpu.filter(|_| allow_hw),
                riv_hybrid::VideoSet::from_bits(s.riv_video_mask), allow_hw,
            )?);
        }
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        if allow_hw && inner.is_none() {
            let probed = available_codecs();
            let mut order = vec![s.codec];
            if s.codec != Codec::H264 {
                order.push(Codec::H264);
            }
            for codec in order {
                if matches!(codec, Codec::Riv | Codec::AV1High) { continue; }
                if codec != Codec::H264 && (!probed.contains(&codec) || is_codec_blacklisted(codec))
                {
                    continue;
                }
                match hardware_encoder(codec, size(codec), s.fps, kbps, gpu) {
                    Ok(e) => {
                        inner = Some(e);
                        break;
                    }
                    Err(e) => {
                        warn!(?codec, "hardware encoder unavailable: {e:#}");
                        if codec != Codec::H264 && blacklist_on_fail {
                            blacklist_codec(codec);
                        }
                    }
                }
            }
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        let _ = (allow_hw, gpu, blacklist_on_fail);

        let inner = match inner {
            Some(e) => e,
            None => {
                let (w, h) = size(Codec::H264);
                Box::new(software::OpenH264Encoder::new(w, h, s.fps, kbps).context("OpenH264")?)
            }
        };
        let gpu = gpu.is_some() && inner.takes_gpu();
        let i = inner.info();
        let took_ms = started.elapsed().as_millis() as u64;
        info!(encoder = %i.name, hw = i.hardware, gpu, codec = ?i.codec, src_w, src_h, w = i.width, h = i.height, kbps, took_ms, "encoder created");
        Ok(Self {
            inner,
            resizers: (0..resize_threads()).map(|_| fir::Resizer::new()).collect(),
            scaled: Vec::new(),
            src_w,
            src_h,
            fps: s.fps,
            max_short: s.max_short,
            codec: s.codec,
            source: frame.gpu.as_ref().map(GpuFrame::source),
            gpu,
            gpu_gen,
            riv_video_mask: s.riv_video_mask,
        })
    }

    pub fn compatible(&self, frame: &Frame, s: &QualitySettings) -> bool {
        self.src_w == frame.width
            && self.src_h == frame.height
            && self.source == frame.gpu.as_ref().map(GpuFrame::source)
            && self.fps == s.fps
            && self.max_short == s.max_short
            && self.codec == s.codec
            && (s.codec != Codec::Riv || s.riv_video_mask == self.riv_video_mask)
            && self.gpu_gen == super::gpu::generation()
    }

    pub fn info(&self) -> &EncoderInfo {
        self.inner.info()
    }

    pub fn request_refinement(&mut self) -> bool { self.inner.request_refinement() }

    pub fn uses_gpu(&self) -> bool {
        self.gpu
    }

    pub fn set_bitrate(&mut self, kbps: u32) {
        self.inner.set_bitrate(kbps);
    }

    pub fn set_fps(&mut self, fps: u8) -> bool {
        if self.fps == fps {
            return true;
        }
        if self.inner.set_fps(fps.max(1)) {
            self.fps = fps;
            true
        } else {
            false
        }
    }

    pub fn ltr_slots(&self) -> u8 {
        self.inner.ltr_slots()
    }

    pub fn set_ltr(&mut self, ctl: LtrControl) {
        self.inner.set_ltr(ctl);
    }

    pub fn encode(&mut self, frame: &Frame, force_key: bool) -> Result<Option<EncodedFrame>> {
        if self.gpu
            && let Some(g) = &frame.gpu
        {
            return self.inner.encode_gpu(g, force_key);
        }
        let (w, h) = (self.inner.info().width, self.inner.info().height);
        let data = frame.pixels()?;
        let crop_only = crop_only((frame.width, frame.height), (w, h));
        let bgra: &[u8] = if crop_only && frame.width == w {
            &data[..(w * h * 4) as usize]
        } else if crop_only {
            self.scaled.resize((w * h * 4) as usize, 0);
            let (src_row, dst_row) = (frame.width as usize * 4, w as usize * 4);
            for y in 0..h as usize {
                self.scaled[y * dst_row..(y + 1) * dst_row]
                    .copy_from_slice(&data[y * src_row..y * src_row + dst_row]);
            }
            &self.scaled
        } else {
            let src =
                fir::images::ImageRef::new(frame.width, frame.height, data, fir::PixelType::U8x4)
                    .map_err(|e| anyhow!("invalid source image: {e}"))?;
            self.scaled.resize((w * h * 4) as usize, 0);
            resize_striped(
                &src,
                (frame.width, frame.height),
                &mut self.scaled,
                (w, h),
                &mut self.resizers,
            )?;
            &self.scaled
        };
        self.inner.encode(bgra, force_key)
    }
}

#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) const AV1_TEMPORAL_DELIMITER: [u8; 2] = [0x12, 0x00];

#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) fn annexb_nal_types(data: &[u8], hevc: bool) -> impl Iterator<Item = u8> + '_ {
    let mut i = 0usize;
    std::iter::from_fn(move || {
        while i + 3 < data.len() {
            if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
                let b = data[i + 3];
                i += 3;
                return Some(if hevc { (b >> 1) & 0x3f } else { b & 0x1f });
            }
            i += 1;
        }
        None
    })
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LengthPrefixedScan {
    pub annexb_len: usize,
    pub key: bool,
    pub has_param_sets: bool,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn scan_length_prefixed_nals(
    raw: &[u8],
    nal_len: usize,
    hevc: bool,
) -> Result<LengthPrefixedScan, String> {
    if !(1..=4).contains(&nal_len) {
        return Err(format!("invalid NAL length size: {nal_len}"));
    }
    let mut off = 0usize;
    let mut annexb_len = 0usize;
    let mut key = false;
    let (mut has_vps, mut has_sps, mut has_pps) = (false, false, false);
    while off + nal_len <= raw.len() {
        let size = raw[off..off + nal_len]
            .iter()
            .fold(0usize, |n, &b| (n << 8) | b as usize);
        off += nal_len;
        if size == 0 {
            continue;
        }
        let end = off
            .checked_add(size)
            .filter(|&e| e <= raw.len())
            .ok_or("truncated NAL unit in the encoder output")?;
        let hdr = raw[off];
        if hevc {
            let t = (hdr >> 1) & 0x3f;
            key |= (16..=21).contains(&t);
            has_vps |= t == 32;
            has_sps |= t == 33;
            has_pps |= t == 34;
        } else {
            let t = hdr & 0x1f;
            key |= t == 5;
            has_sps |= t == 7;
            has_pps |= t == 8;
        }
        annexb_len = annexb_len
            .checked_add(4 + size)
            .ok_or("Annex-B output size overflow")?;
        off = end;
    }
    let has_param_sets = if hevc {
        has_vps && has_sps && has_pps
    } else {
        has_sps && has_pps
    };
    Ok(LengthPrefixedScan {
        annexb_len,
        key,
        has_param_sets,
    })
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn write_length_prefixed_as_annexb(
    raw: &[u8],
    nal_len: usize,
    annexb_len: usize,
    prepend_params: &[&[u8]],
) -> Result<Vec<u8>, String> {
    const START_CODE: [u8; 4] = [0, 0, 0, 1];
    if !(1..=4).contains(&nal_len) {
        return Err(format!("invalid NAL length size: {nal_len}"));
    }
    let params_len: usize = prepend_params
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| 4 + p.len())
        .sum();
    let mut out = Vec::with_capacity(params_len.saturating_add(annexb_len));
    for p in prepend_params {
        if p.is_empty() {
            continue;
        }
        out.extend_from_slice(&START_CODE);
        out.extend_from_slice(p);
    }
    let mut off = 0usize;
    while off + nal_len <= raw.len() {
        let size = raw[off..off + nal_len]
            .iter()
            .fold(0usize, |n, &b| (n << 8) | b as usize);
        off += nal_len;
        if size == 0 {
            continue;
        }
        let end = off
            .checked_add(size)
            .filter(|&e| e <= raw.len())
            .ok_or("truncated NAL unit in the encoder output")?;
        out.extend_from_slice(&START_CODE);
        out.extend_from_slice(&raw[off..end]);
        off = end;
    }
    Ok(out)
}

#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) fn parse_av1_obu(data: &[u8], offset: usize) -> Option<(u8, usize, usize)> {
    let mut i = offset;
    let hdr = *data.get(i)?;
    i += 1;
    if hdr & 0x80 != 0 {
        return None;
    }
    let obu_type = (hdr >> 3) & 0x0f;
    let has_ext = (hdr >> 2) & 1 != 0;
    let has_size = (hdr >> 1) & 1 != 0;
    if has_ext {
        if i >= data.len() {
            return None;
        }
        i += 1;
    }
    if !has_size {
        return Some((obu_type, data.len() - i, data.len()));
    }
    let mut size = 0u64;
    let mut shift = 0u32;
    let mut done = false;
    while i < data.len() && shift < 56 {
        let b = data[i];
        i += 1;
        size |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            done = true;
            break;
        }
        shift += 7;
    }
    if !done || size > u64::from(u32::MAX) {
        return None;
    }
    let size = usize::try_from(size).ok()?;
    if size > data.len().saturating_sub(i) {
        return None;
    }
    Some((obu_type, size, i + size))
}

#[cfg(test)]
pub(crate) fn av1_has_sequence_header(data: &[u8]) -> bool {
    let mut i = 0usize;
    while i < data.len() {
        let Some((obu_type, size, next)) = parse_av1_obu(data, i) else {
            return false;
        };
        if obu_type == 1 && size > 0 {
            return true;
        }
        i = next;
    }
    false
}

#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) fn av1_is_key_frame_with_sequence_header(data: &[u8]) -> bool {
    let mut i = 0usize;
    let mut reduced_still = None;
    while i < data.len() {
        let Some((obu_type, size, next)) = parse_av1_obu(data, i) else {
            return false;
        };
        let payload = &data[next - size..next];
        match obu_type {
            1 if size > 0 => reduced_still = Some(payload[0] & 0x08 != 0),
            3 | 6 if size > 0 => {
                let Some(reduced) = reduced_still else {
                    return false;
                };
                return reduced || (payload[0] & 0x80 == 0 && (payload[0] >> 5) & 0x03 == 0);
            }
            _ => {}
        }
        i = next;
    }
    false
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn ensure_av1_temporal_delimiter(data: Vec<u8>) -> Vec<u8> {
    if let Some((2, 0, _)) = parse_av1_obu(&data, 0) {
        return data;
    }
    let mut out = Vec::with_capacity(AV1_TEMPORAL_DELIMITER.len() + data.len());
    out.extend_from_slice(&AV1_TEMPORAL_DELIMITER);
    out.extend_from_slice(&data);
    out
}

#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) fn is_sync_keyframe_with_headers(codec: Codec, data: &[u8]) -> bool {
    match codec {
        Codec::H264 => {
            let (mut idr, mut sps, mut pps) = (false, false, false);
            for t in annexb_nal_types(data, false) {
                idr |= t == 5;
                sps |= t == 7;
                pps |= t == 8;
            }
            idr && sps && pps
        }
        Codec::H265 => {
            let (mut irap, mut vps, mut sps, mut pps) = (false, false, false, false);
            for t in annexb_nal_types(data, true) {
                irap |= (16..=21).contains(&t);
                vps |= t == 32;
                sps |= t == 33;
                pps |= t == 34;
            }
            irap && vps && sps && pps
        }
        Codec::AV1 => av1_is_key_frame_with_sequence_header(data),
        Codec::AV1High | Codec::Riv | Codec::Unknown(_) => false,
    }
}

#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) fn extract_parameter_sets(codec: Codec, data: &[u8]) -> Option<Vec<u8>> {
    if !matches!(codec, Codec::H264 | Codec::H265) {
        return None;
    }
    let hevc = codec == Codec::H265;
    let mut nals: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i + 3 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 0 && data[i + 3] == 1 {
            nals.push((i, 4));
            i += 4;
        } else if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            nals.push((i, 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    if nals.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    let (mut has_vps, mut has_sps, mut has_pps) = (false, false, false);
    for (idx, &(sc_pos, sc_len)) in nals.iter().enumerate() {
        let hdr_pos = sc_pos + sc_len;
        let Some(&hdr) = data.get(hdr_pos) else {
            continue;
        };
        let nal_end = nals
            .get(idx + 1)
            .map_or(data.len(), |&(next_sc, _)| next_sc);
        let nal_type = if hevc { (hdr >> 1) & 0x3f } else { hdr & 0x1f };
        let is_param = if hevc {
            match nal_type {
                32 => {
                    has_vps = true;
                    true
                }
                33 => {
                    has_sps = true;
                    true
                }
                34 => {
                    has_pps = true;
                    true
                }
                _ => false,
            }
        } else {
            match nal_type {
                7 => {
                    has_sps = true;
                    true
                }
                8 => {
                    has_pps = true;
                    true
                }
                _ => false,
            }
        };
        if is_param {
            out.extend_from_slice(&data[sc_pos..nal_end]);
        }
    }
    let complete = if hevc {
        has_vps && has_sps && has_pps
    } else {
        has_sps && has_pps
    };
    complete.then_some(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum AsyncWaitAction {
    PullOutput,
    ReturnNoneForMoreInput,
    PumpMore,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn decide_async_wait(
    have_output: u32,
    need_input: u32,
    in_flight: u32,
    grace_elapsed: bool,
) -> AsyncWaitAction {
    if have_output > 0 {
        AsyncWaitAction::PullOutput
    } else if need_input > 0 && in_flight < 4 && grace_elapsed {
        AsyncWaitAction::ReturnNoneForMoreInput
    } else {
        AsyncWaitAction::PumpMore
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static BLACKLIST_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn true_color_does_not_require_hardware_or_reuse_a_420_encoder() {
        let frame = synthetic(640, 360);
        let mut s = QualitySettings {
            codec: Codec::AV1High,
            max_short: 270,
            ..Default::default()
        };
        for allow_hw in [false, true] {
            let mut enc = Encoder::new(&frame, &s, 4000, allow_hw, true, true).unwrap();
            let info = enc.info();
            assert_eq!(info.codec, Codec::AV1High);
            assert!(!info.hardware && !enc.uses_gpu());
            assert_eq!((info.width, info.height), (480, 270));
            assert!(enc.encode(&frame, true).unwrap().unwrap().key);
            assert!(enc.compatible(&frame, &s));
            for codec in [Codec::H264, Codec::AV1] {
                assert!(!enc.compatible(&frame, &QualitySettings { codec, ..s }));
            }
        }
        s.codec = Codec::AV1;
        let main = Encoder::new(&frame, &s, 4000, false, false, true).unwrap();
        assert_eq!(main.info().codec, Codec::H264, "never auto-select 4:4:4");
    }

    #[test]
    fn sizes() {
        assert_eq!(target_size(1920, 1080, 0), (1920, 1080));
        assert_eq!(target_size(1921, 1081, 0), (1920, 1080));
        assert_eq!(target_size(5120, 2880, 0), (3840, 2160));
        assert_eq!(target_size(1440, 2560, 0), (1440, 2560));
        assert_eq!(target_size(3840, 2160, 1080), (1920, 1080));
        assert_eq!(target_size(2560, 1600, 1080), (1728, 1080));
        assert_eq!(target_size(1280, 720, 1080), (1280, 720));
        assert_eq!(target_size(1080, 1920, 720), (720, 1280));
    }

    #[test]
    fn nal_scan() {
        let d = [0, 0, 0, 1, 0x67, 9, 0, 0, 1, 0x68, 0, 0, 0, 1, 0x65, 1];
        assert_eq!(
            annexb_nal_types(&d, false).collect::<Vec<_>>(),
            vec![7, 8, 5]
        );
    }

    #[test]
    fn sync_keyframe_headers_check() {
        let h264_idr = [
            0, 0, 0, 1, 0x67, 0x42, 0, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65, 0x88,
        ];
        assert!(is_sync_keyframe_with_headers(Codec::H264, &h264_idr));
        let h264_no_sps = [0, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65, 0x88];
        assert!(!is_sync_keyframe_with_headers(Codec::H264, &h264_no_sps));

        let h265_idr = [
            0, 0, 0, 1, 0x40, 0x01, 0, 0, 0, 1, 0x42, 0x01, 0, 0, 0, 1, 0x44, 0x01, 0, 0, 0, 1,
            0x26, 0x01,
        ];
        assert!(is_sync_keyframe_with_headers(Codec::H265, &h265_idr));
        let h265_no_vps = [
            0, 0, 0, 1, 0x42, 0x01, 0, 0, 0, 1, 0x44, 0x01, 0, 0, 0, 1, 0x26, 0x01,
        ];
        assert!(!is_sync_keyframe_with_headers(Codec::H265, &h265_no_vps));

        let av1_key = [0x12, 0x00, 0x0a, 0x02, 0x00, 0x00, 0x32, 0x02, 0x10, 0x00];
        assert!(is_sync_keyframe_with_headers(Codec::AV1, &av1_key));
        let av1_inter = [0x12, 0x00, 0x0a, 0x02, 0x00, 0x00, 0x32, 0x02, 0x20, 0x00];
        assert!(!is_sync_keyframe_with_headers(Codec::AV1, &av1_inter));
        let av1_no_seq = [0x12, 0x00, 0x32, 0x02, 0x10, 0x00];
        assert!(!is_sync_keyframe_with_headers(Codec::AV1, &av1_no_seq));
    }

    #[test]
    fn blacklist_only_affects_non_h264() {
        let _guard = BLACKLIST_TEST_LOCK.lock().unwrap();
        clear_blacklist_for_test();
        blacklist_codec(Codec::H264);
        assert!(!is_codec_blacklisted(Codec::H264));
        blacklist_codec(Codec::AV1);
        assert!(is_codec_blacklisted(Codec::AV1));
        assert!(!is_codec_blacklisted(Codec::H265));
        blacklist_codec(Codec::H265);
        assert!(is_codec_blacklisted(Codec::H265));
        retry_codec(Codec::H265);
        assert!(!is_codec_blacklisted(Codec::H265));
        assert!(is_codec_blacklisted(Codec::AV1));
        clear_blacklist_for_test();
    }

    #[test]
    fn probe_token_and_output_parsing() {
        assert_eq!(codec_from_probe_token("h265"), Some(Codec::H265));
        assert_eq!(codec_from_probe_token("hevc"), Some(Codec::H265));
        assert_eq!(codec_from_probe_token("av1"), Some(Codec::AV1));
        assert_eq!(codec_from_probe_token("bogus"), None);

        assert!(parse_probe_output("OK av1\n", Codec::AV1));
        assert!(parse_probe_output("driver log\nOK h265\n", Codec::H265));
        assert!(!parse_probe_output("OK h265\n", Codec::AV1));
        assert!(!parse_probe_output("FAIL av1\n", Codec::AV1));
    }

    #[cfg(unix)]
    #[test]
    fn subprocess_probe_handles_success_failure_and_timeout() {
        let mut ok_cmd = Command::new("sh");
        ok_cmd.args(["-c", "echo OK av1"]);
        let out = run_probe_command(ok_cmd, Duration::from_millis(500)).unwrap();
        assert!(out.status.success());
        assert!(parse_probe_output(
            &String::from_utf8_lossy(&out.stdout),
            Codec::AV1
        ));

        let mut fail_cmd = Command::new("sh");
        fail_cmd.args(["-c", "echo broken >&2; exit 1"]);
        let out = run_probe_command(fail_cmd, Duration::from_millis(500)).unwrap();
        assert!(!out.status.success());

        let mut hang_cmd = Command::new("sh");
        hang_cmd.args(["-c", "sleep 10"]);
        let started = Instant::now();
        let err = run_probe_command(hang_cmd, Duration::from_millis(120)).unwrap_err();
        assert!(err.to_string().contains("timed out"));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn run_probe_command_drains_large_output_without_deadlock() {
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "dd if=/dev/zero bs=4096 count=64 2>/dev/null; dd if=/dev/zero bs=4096 count=320 >&2 2>/dev/null",
        ]);
        let out = run_probe_command(cmd, Duration::from_secs(2)).unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout.len(), 64 * 4096);
        assert_eq!(out.stderr.len(), 1024 * 1024);
    }

    fn synthetic(w: u32, h: u32) -> Frame {
        let mut data = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                data[i] = (x % 256) as u8;
                data[i + 1] = (y % 256) as u8;
                data[i + 2] = ((x / 8 + y / 8) % 2 * 255) as u8;
                data[i + 3] = 255;
            }
        }
        Frame::from_pixels(w, h, data, std::time::Instant::now())
    }

    fn check(codec: Codec, allow_hw: bool) -> Option<String> {
        let frame = synthetic(1281, 721);
        let s = QualitySettings {
            codec,
            max_short: 0,
            ..Default::default()
        };
        let mut enc = Encoder::new(&frame, &s, 3000, allow_hw, true, false).unwrap();
        assert!(!enc.uses_gpu());
        if enc.info().codec != codec {
            return None;
        }
        assert_eq!((enc.info().width, enc.info().height), (1280, 720));
        let mut got_key = false;
        for i in 0..10 {
            if let Some(f) = enc.encode(&frame, i == 0).unwrap() {
                got_key |= f.key;
                assert!(!f.data.is_empty());
            }
        }
        enc.set_bitrate(1000);
        let _ = enc.encode(&frame, true).unwrap();
        assert!(got_key, "{codec:?} 没有产生关键帧");
        Some(enc.info().name.clone())
    }

    #[test]
    fn striped_resize_matches_whole() {
        let src = synthetic(2880, 1800);
        let img =
            fir::images::ImageRef::new(2880, 1800, src.pixels().unwrap(), fir::PixelType::U8x4)
                .unwrap();
        for (w, h) in [
            (1728u32, 1080u32),
            (1590, 994),
            (1554, 972),
            (576, 360),
            (320, 200),
        ] {
            let mut whole = vec![0u8; (w * h * 4) as usize];
            let mut one = [fir::Resizer::new()];
            resize_striped(&img, (2880, 1800), &mut whole, (w, h), &mut one).unwrap();
            for n in [2, 3, 4] {
                let mut striped = vec![1u8; whole.len()];
                let mut rs: Vec<_> = (0..n).map(|_| fir::Resizer::new()).collect();
                resize_striped(&img, (2880, 1800), &mut striped, (w, h), &mut rs).unwrap();
                assert!(striped == whole, "{w}x{h} 分 {n} 条与整幅缩放不同");
            }
        }
    }

    #[test]
    fn striped_resize_keeps_last_crop_inside_source() {
        // 2037×1372 → 1500×1010 分四条时，最后 251 行的下边界算成 1372.0000000000002。
        for (sw, sh, limit) in [(2037, 1372, 1010), (176, 121, 110)] {
            let src = synthetic(sw, sh);
            let img =
                fir::images::ImageRef::new(sw, sh, src.pixels().unwrap(), fir::PixelType::U8x4)
                    .unwrap();
            let size = target_size(sw, sh, limit);
            let mut out = vec![0; (size.0 * size.1 * 4) as usize];
            let mut resizers: [_; 4] = std::array::from_fn(|_| fir::Resizer::new());
            resize_striped(&img, (sw, sh), &mut out, size, &mut resizers).unwrap();
            assert_eq!(out.last(), Some(&255));
        }
    }

    #[test]
    fn software_h264() {
        assert_eq!(check(Codec::H264, false).as_deref(), Some("OpenH264"));
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    #[test]
    fn hardware_all() {
        let _guard = BLACKLIST_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for c in available_codecs().into_iter().filter(|c| !matches!(c, Codec::AV1High | Codec::Riv)) {
            match check(c, true) {
                Some(name) => println!("{c:?}: {name}"),
                None => println!("{c:?}: 回退到其他编码器"),
            }
        }
    }

    #[test]
    fn probe_args_parsing() {
        let s = |xs: &[&str]| xs.iter().map(|v| (*v).to_string()).collect::<Vec<_>>();
        assert_eq!(
            parse_probe_args(&s(&["h265"])).unwrap(),
            (Codec::H265, None, None)
        );
        assert_eq!(
            parse_probe_args(&s(&[
                "av1",
                "--luid",
                "0x0000000100020003",
                "--vendor",
                "10de"
            ]))
            .unwrap(),
            (Codec::AV1, Some(0x0000_0001_0002_0003), Some(0x10de))
        );
        assert_eq!(
            parse_probe_args(&s(&["--vendor", "0X8086", "hevc"])).unwrap(),
            (Codec::H265, None, Some(0x8086))
        );
        assert!(parse_probe_args(&s(&[])).is_err());
        assert!(parse_probe_args(&s(&["vp9"])).is_err());
        assert!(parse_probe_args(&s(&["h265", "--luid"])).is_err());
        assert!(parse_probe_args(&s(&["h265", "--vendor", "zzzz"])).is_err());
        assert!(parse_probe_args(&s(&["h265", "--bogus"])).is_err());
    }

    #[test]
    fn gpu_preference_switching_clears_blacklist_and_forces_h264() {
        let _guard = BLACKLIST_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        struct Restore;
        impl Drop for Restore {
            fn drop(&mut self) {
                crate::host::gpu::set_preference_for_test(crate::host::gpu::GpuPreference::Auto);
                clear_blacklist_for_test();
            }
        }
        let _restore = Restore;

        blacklist_codec(Codec::H265);
        assert!(is_codec_blacklisted(Codec::H265));

        crate::host::gpu::set_preference_for_test(crate::host::gpu::GpuPreference::Software);
        assert!(!is_codec_blacklisted(Codec::H265));
        assert!(available_codecs().iter().all(|c| matches!(c, Codec::H264 | Codec::AV1High | Codec::Riv)));

        let frame = synthetic(640, 360);
        let settings = QualitySettings {
            codec: Codec::H265,
            max_short: 0,
            ..Default::default()
        };
        let enc = Encoder::new(&frame, &settings, 2000, true, true, false).unwrap();
        assert_eq!(enc.info().name, "OpenH264");
        assert!(enc.compatible(&frame, &settings));

        crate::host::gpu::set_preference_for_test(crate::host::gpu::GpuPreference::Auto);
        assert!(!enc.compatible(&frame, &settings));
    }

    #[test]
    fn extract_parameter_sets_h265_and_h264() {
        let hevc = [
            0, 0, 0, 1, 0x40, 0x01, 0x0c, 0, 0, 1, 0x42, 0x01, 0xaa, 0, 0, 0, 1, 0x44, 0x01, 0xbb,
            0, 0, 0, 1, 0x26, 0x01, 0xff,
        ];
        let ps = extract_parameter_sets(Codec::H265, &hevc).unwrap();
        assert_eq!(ps, &hevc[..20]);

        let missing_pps = [
            0, 0, 0, 1, 0x40, 0x01, 0, 0, 0, 1, 0x42, 0x01, 0, 0, 0, 1, 0x26, 0x01,
        ];
        assert!(extract_parameter_sets(Codec::H265, &missing_pps).is_none());

        let h264 = [
            0, 0, 0, 1, 0x67, 0x42, 0, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65, 0x88,
        ];
        let ps264 = extract_parameter_sets(Codec::H264, &h264).unwrap();
        assert_eq!(ps264, &h264[..12]);

        assert!(extract_parameter_sets(Codec::AV1, &hevc).is_none());
    }

    #[test]
    fn async_wait_decision_prevents_priming_deadlock() {
        assert_eq!(
            decide_async_wait(1, 0, 1, false),
            AsyncWaitAction::PullOutput
        );
        assert_eq!(decide_async_wait(0, 1, 1, false), AsyncWaitAction::PumpMore);
        assert_eq!(
            decide_async_wait(0, 1, 1, true),
            AsyncWaitAction::ReturnNoneForMoreInput
        );
        assert_eq!(decide_async_wait(0, 0, 1, true), AsyncWaitAction::PumpMore);
        assert_eq!(decide_async_wait(0, 1, 4, true), AsyncWaitAction::PumpMore);
    }

    #[test]
    fn timed_out_probe_retries_until_cap() {
        let now = Instant::now();
        let later = now + Duration::from_secs(30);
        assert!(!should_retry_probed(None, later, 0));
        assert!(!should_retry_probed(Some(later), now, 0));
        assert!(should_retry_probed(Some(now), now, 0));
        assert!(should_retry_probed(Some(now), later, 1));
        assert!(!should_retry_probed(Some(now), later, 2));
    }

    #[test]
    fn codec_diagnostics_records_entries_and_blacklist() {
        let _guard = BLACKLIST_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        clear_blacklist_for_test();
        if let Some(diag) = DIAGNOSTICS.get() {
            diag.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
        record_diagnostic(Codec::H265, "supported");
        assert!(codec_diagnostics().iter().any(|s| s == "h265: supported"));
        blacklist_codec(Codec::H265);
        assert!(
            codec_diagnostics()
                .iter()
                .any(|s| s == "h265: supported (blacklisted)")
        );
        clear_blacklist_for_test();
        if let Some(diag) = DIAGNOSTICS.get() {
            diag.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
    }

    #[test]
    fn length_prefixed_scan_and_annexb_writer() {
        // H.264 IDR without inline param sets -> key = true, has_param_sets = false
        let h264_idr = [0, 0, 0, 2, 0x65, 0xaa, 0, 0, 0, 1, 0x41];
        let scan = scan_length_prefixed_nals(&h264_idr, 4, false).unwrap();
        assert_eq!(
            scan,
            LengthPrefixedScan {
                annexb_len: 11,
                key: true,
                has_param_sets: false,
            }
        );
        let with_params = write_length_prefixed_as_annexb(
            &h264_idr,
            4,
            scan.annexb_len,
            &[&[0x67, 0x42], &[0x68, 0xce]],
        )
        .unwrap();
        assert_eq!(
            with_params,
            vec![
                0, 0, 0, 1, 0x67, 0x42, 0, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65, 0xaa, 0, 0, 0, 1,
                0x41
            ]
        );

        // H.264 keyframe already containing inline SPS+PPS -> has_param_sets = true
        let h264_inline = [
            0, 0, 0, 2, 0x67, 0x42, 0, 0, 0, 2, 0x68, 0xce, 0, 0, 0, 2, 0x65, 0x88,
        ];
        let inline_scan = scan_length_prefixed_nals(&h264_inline, 4, false).unwrap();
        assert!(inline_scan.key && inline_scan.has_param_sets);

        // H.264 P-frame (2-byte NAL length) -> key = false
        let p_2byte = [0, 2, 0x41, 0x9a];
        let p_scan = scan_length_prefixed_nals(&p_2byte, 2, false).unwrap();
        assert!(!p_scan.key && !p_scan.has_param_sets);
        assert_eq!(
            write_length_prefixed_as_annexb(&p_2byte, 2, p_scan.annexb_len, &[]).unwrap(),
            vec![0, 0, 0, 1, 0x41, 0x9a]
        );

        // H.265 IDR (NAL type 19 -> header byte 0x26), without and with inline VPS/SPS/PPS
        let hevc_idr = [0, 0, 0, 2, 0x26, 0x01];
        let hevc_scan = scan_length_prefixed_nals(&hevc_idr, 4, true).unwrap();
        assert!(hevc_scan.key && !hevc_scan.has_param_sets);

        let hevc_inline = [
            0, 0, 0, 2, 0x40, 0x01, // VPS (32)
            0, 0, 0, 2, 0x42, 0x01, // SPS (33)
            0, 0, 0, 2, 0x44, 0x01, // PPS (34)
            0, 0, 0, 2, 0x26, 0x01, // IDR_W_RADL (19)
        ];
        let hevc_inline_scan = scan_length_prefixed_nals(&hevc_inline, 4, true).unwrap();
        assert!(hevc_inline_scan.key && hevc_inline_scan.has_param_sets);

        // H.265 reserved IRAP NAL types 22 (0x2c) and 23 (0x2e) must NOT be classified as keyframes
        let hevc_reserved_22 = [0, 0, 0, 2, 22 << 1, 0x01];
        assert!(
            !scan_length_prefixed_nals(&hevc_reserved_22, 4, true)
                .unwrap()
                .key
        );
        let hevc_reserved_23 = [0, 0, 0, 2, 23 << 1, 0x01];
        assert!(
            !scan_length_prefixed_nals(&hevc_reserved_23, 4, true)
                .unwrap()
                .key
        );

        // Error handling: invalid nal_len and truncated NAL unit
        assert!(scan_length_prefixed_nals(&h264_idr, 0, false).is_err());
        assert!(scan_length_prefixed_nals(&h264_idr, 5, false).is_err());
        assert!(scan_length_prefixed_nals(&[0, 0, 0, 9, 0x65], 4, false).is_err());
        assert!(write_length_prefixed_as_annexb(&[0, 0, 0, 9, 0x65], 4, 13, &[]).is_err());
    }

    #[test]
    fn encoder_hot_set_fps_updates_compatibility() {
        struct MockEncoder {
            info: EncoderInfo,
            allow_fps: bool,
            last_fps: Option<u8>,
        }
        impl VideoEncoder for MockEncoder {
            fn info(&self) -> &EncoderInfo {
                &self.info
            }
            fn set_bitrate(&mut self, _kbps: u32) {}
            fn set_fps(&mut self, fps: u8) -> bool {
                if self.allow_fps {
                    self.last_fps = Some(fps);
                    true
                } else {
                    false
                }
            }
            fn encode(&mut self, _bgra: &[u8], _force_key: bool) -> Result<Option<EncodedFrame>> {
                Ok(None)
            }
        }

        let make_enc = |allow_fps: bool| Encoder {
            inner: Box::new(MockEncoder {
                info: EncoderInfo {
                    codec: Codec::H264,
                    name: "Mock".into(),
                    hardware: true,
                    width: 64,
                    height: 64,
                    stream: 0,
                },
                allow_fps,
                last_fps: None,
            }),
            resizers: Vec::new(),
            scaled: Vec::new(),
            src_w: 64,
            src_h: 64,
            fps: 30,
            max_short: 0,
            codec: Codec::H264,
            source: None,
            gpu: false,
            gpu_gen: crate::host::gpu::generation(),
            riv_video_mask: 0,
        };
        let frame = Frame::from_pixels(64, 64, vec![0; 64 * 64 * 4], Instant::now());
        let s60 = QualitySettings {
            fps: 60,
            bitrate_kbps: 4000,
            max_short: 0,
            adaptive: true,
            codec: Codec::H264,
            draw_cursor: false,
            video_paused: false,
            riv_video_mask: 0,
        };

        let mut hot = make_enc(true);
        assert!(!hot.compatible(&frame, &s60));
        assert!(hot.set_fps(60));
        assert!(hot.compatible(&frame, &s60));
        assert!(hot.set_fps(60));

        let mut rigid = make_enc(false);
        assert!(!rigid.compatible(&frame, &s60));
        assert!(!rigid.set_fps(60));
        assert!(!rigid.compatible(&frame, &s60));
    }
}
