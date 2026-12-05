//! 视频编码。
//!
//! * **硬件编码**（优先）：Windows Media Foundation 硬件 MFT（NVENC / Quick Sync / AMF），
//!   支持 H.264 / H.265 / AV1；macOS VideoToolbox，支持 H.264 / H.265；
//!   Linux GStreamer VA-API（Intel / AMD）与 NVENC（NVIDIA），支持 H.264 / H.265 / AV1。几乎不占用 CPU；
//! * **软件编码**（兜底）：OpenH264 屏幕内容模式。
//!
//! 被控端只在画面变化时才编码，静止画面完全不占带宽。
//!
//! # 画面怎么到编码器
//!
//! * **GPU 零拷贝**（硬件编码、画面在 GPU 上时）：画面不离开显卡。Windows 用 `ID3D11VideoProcessor` 缩放并转成 NV12，
//!   `MFCreateDXGISurfaceBuffer` 直接交给硬件 MFT（见 mf.rs）；macOS 的 ScreenCaptureKit 采集时就按编码尺寸输出 NV12，
//!   `CVPixelBuffer` 原样交给 VideoToolbox（见 vt.rs、`capture/sck.rs`）。省掉了读回、大块拷贝、CPU 缩放和色彩转换
//!   （4K、Retina 屏上这些加起来每帧十几毫秒）；
//! * **CPU 回退**：软件编码、Linux（X11 采集在内存里，转换 NV12 后交给 GStreamer 硬件编码器）或显卡不支持零拷贝时，
//!   读出 BGRA，按需缩放并转换成 YUV 4:2:0。

#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(windows)]
pub(crate) mod mf;
mod software;
#[cfg(target_os = "macos")]
mod vt;

use std::collections::HashSet;
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use airhand_proto::session::{Codec, EncoderInfo, QualitySettings};
use anyhow::{Context, Result, anyhow, bail};
use fast_image_resize as fir;
use tracing::{info, warn};

use super::capture::{Frame, GpuFrame};

/// 硬件编码器普遍支持的最大分辨率（同时也是 OpenH264 Level 5.2 的上限）
const MAX_LONG: u32 = 3840;
const MAX_SHORT: u32 = 2160;

/// 缩放时每条至少这么多行：太小的画面分条不划算
const MIN_STRIPE_ROWS: u32 = 128;

/// 缩放分成几条同时做（编码线程自己做其中一条）：一半的核，最多 4 条。
///
/// 缩放在每一帧的关键路径上（采集 → 缩放 → 色彩转换 → 编码 → 发送），省下的时间直接就是每帧的延迟。
/// 实测 Apple M1、30 fps、2880×1800 → 1728×1080：单线程约 18.5 ms，分 4 条约 9 ms；
/// 代价是 CPU 总时间多出约 80%（多出来的核频率低一些，有的落在能效核上）。只在画面变化、需要缩放时才有
fn resize_threads() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        std::thread::available_parallelism()
            .map_or(1, |n| n.get() / 2)
            .clamp(1, 4)
    })
}

/// 把 `src` 缩放进 `dst`（紧密排列的 `w`×`h` BGRA）：按输出的行分成几条，每条用自己的缩放器同时缩放。
///
/// 每条只裁出对应的源区域，卷积仍然会用到区域外的像素，所以结果与整幅缩放逐像素相同
///（见测试 `striped_resize_matches_whole`）。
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
        let opts = fir::ResizeOptions::new()
            .resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::CatmullRom))
            .use_alpha(false)
            .crop(0.0, y0 as f64 * scale, src_w as f64, rows as f64 * scale);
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
    /// 编码器报告的长期参考帧（只有 [`VideoEncoder::ltr_slots`] 不为 0 的编码器才有）
    pub ltr: Option<LtrReport>,
}

/// 下一帧的长期参考帧控制（见 `airhand_link::refs`）。只对 [`VideoEncoder::ltr_slots`] 不为 0 的编码器有意义，
/// 编完那一帧就失效
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LtrControl {
    /// 把这一帧标成长期参考帧，放进这个槽位（替换掉槽位里原来的）
    pub mark: Option<u8>,
    /// 这一帧只参考这个槽位里的长期参考帧；之后的帧也不再参考这一帧之前的短期参考帧、别的槽位
    /// （参考帧失效：它们控制端可能没有）
    pub recover: Option<u8>,
}

/// 编码器报告的这一帧的长期参考帧（编码器在关键帧之后可能自己标几帧）
pub use airhand_link::refs::LtrReport;

pub trait VideoEncoder {
    fn info(&self) -> &EncoderInfo;
    /// 更新目标码率。支持动态码率的后端（OpenH264、Media Foundation、VideoToolbox、Linux NVENC）
    /// 会不重建编码器、不产生关键帧地直接生效；无法无关键帧调码率的后端（如 Linux VA-API）
    /// 可能延迟到持续变化或下次关键帧时再下发，并开启新 GOP（由 [`EncodedFrame::key`] 反映实际输出）。
    /// Linux NVENC 的码率持续变化一倍以上时还会按新码率重设 VBV，同样出一个关键帧。
    fn set_bitrate(&mut self, kbps: u32);
    /// 能控制几个长期参考帧的槽位（0：不能，丢了帧只能编关键帧，见 `airhand_link::refs`）
    fn ltr_slots(&self) -> u8 {
        0
    }
    /// 下一帧的长期参考帧控制（[`Self::ltr_slots`] 为 0 时不用调用）
    fn set_ltr(&mut self, _ctl: LtrControl) {}
    /// 编码一帧 BGRA（尺寸已经等于输出尺寸，stride = width * 4）。
    fn encode(&mut self, bgra: &[u8], force_key: bool) -> Result<Option<EncodedFrame>>;
    /// 这个编码器直接编码 GPU 上的画面（[`Self::encode_gpu`]）。是的话只会收到同一路采集的画面
    fn takes_gpu(&self) -> bool {
        false
    }
    /// 编码 GPU 上的一帧：尺寸是采集的尺寸，编码器自己在 GPU 上缩放、转换颜色
    fn encode_gpu(&mut self, _frame: &GpuFrame, _force_key: bool) -> Result<Option<EncodedFrame>> {
        bail!("this encoder only takes frames in memory")
    }
}

fn crop_only((src_w, src_h): (u32, u32), (w, h): (u32, u32)) -> bool {
    src_w >= w && src_h >= h && src_w - w <= 1 && src_h - h <= 1
}

/// 根据短边上限计算输出分辨率（偶数、不超过编码器上限）。`max_short = 0` 表示不限制。
pub fn target_size(src_w: u32, src_h: u32, max_short: u16) -> (u32, u32) {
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

type ProbedCodecsEntry = (u64, Vec<Codec>);

static PROBED: OnceLock<Mutex<Option<ProbedCodecsEntry>>> = OnceLock::new();
static BLACKLIST: OnceLock<Mutex<HashSet<Codec>>> = OnceLock::new();
static PREWARMED: OnceLock<Mutex<bool>> = OnceLock::new();

pub const PROBE_ARG: &str = "--probe-encoders";

fn blacklist_set() -> &'static Mutex<HashSet<Codec>> {
    BLACKLIST.get_or_init(|| Mutex::new(HashSet::new()))
}

/// 将运行时发现失效的硬件编码格式拉黑（仅限 H.265 / AV1；H.264 永远保留）。
pub fn blacklist_codec(codec: Codec) {
    if !matches!(codec, Codec::H265 | Codec::AV1) {
        return;
    }
    let mut guard = blacklist_set().lock().unwrap_or_else(|e| e.into_inner());
    if guard.insert(codec) {
        warn!(?codec, "blacklisting broken hardware codec");
    }
}

pub fn is_codec_blacklisted(codec: Codec) -> bool {
    if !matches!(codec, Codec::H265 | Codec::AV1) {
        return false;
    }
    blacklist_set()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&codec)
}

#[cfg(test)]
pub(crate) fn clear_blacklist_for_test() {
    blacklist_set()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

/// 被控端支持的编码格式（H.264 永远可用，其余取决于硬件编码器试编结果与运行时拉黑状态）。
pub fn on_gpu_preference_changed() {
    if let Some(cache) = PROBED.get() {
        *cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    if let Some(bl) = BLACKLIST.get() {
        bl.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
    #[cfg(target_os = "linux")]
    linux::invalidate_probe_cache();
    #[cfg(not(test))]
    prewarm();
}

pub fn available_codecs() -> Vec<Codec> {
    let cache = PROBED.get_or_init(|| Mutex::new(None));
    let mut cur_gen = super::gpu::generation();
    loop {
        if let Some((cached_gen, list)) =
            cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
            && *cached_gen == cur_gen
        {
            return list
                .iter()
                .copied()
                .filter(|c| *c == Codec::H264 || !is_codec_blacklisted(*c))
                .collect();
        }
        #[allow(unused_mut)]
        let mut list = vec![Codec::H264];
        if !super::gpu::is_software() {
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            for c in [Codec::H265, Codec::AV1] {
                if has_hardware(c) {
                    list.push(c);
                }
            }
        }
        let now_gen = super::gpu::generation();
        if now_gen != cur_gen {
            cur_gen = now_gen;
            continue;
        }
        info!(?list, gpu_gen = cur_gen, "available codecs");
        *cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((cur_gen, list.clone()));
        return list
            .into_iter()
            .filter(|c| *c == Codec::H264 || !is_codec_blacklisted(*c))
            .collect();
    }
}

/// 启动时在后台线程预热硬件编码探测，避免首次建连时卡顿。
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
                let cached_gen = PROBED
                    .get()
                    .and_then(|m| {
                        m.lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .as_ref()
                            .map(|(x, _)| *x)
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

/// 独立的硬件编码探测子进程入口（`airhand --probe-encoders <h265|av1>`）。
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

#[allow(dead_code)]
pub(crate) fn codec_probe_token(codec: Codec) -> Option<&'static str> {
    match codec {
        Codec::H264 => Some("h264"),
        Codec::H265 => Some("h265"),
        Codec::AV1 => Some("av1"),
        Codec::Unknown(_) => None,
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
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to spawn encoder probe subprocess")?;
    let deadline = Instant::now() + timeout;
    loop {
        if child.try_wait()?.is_some() {
            return child
                .wait_with_output()
                .context("failed to collect encoder probe subprocess output");
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("encoder probe subprocess timed out after {timeout:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(windows)]
fn has_hardware(codec: Codec) -> bool {
    mf::has_hardware(codec)
}

#[cfg(target_os = "macos")]
fn has_hardware(codec: Codec) -> bool {
    vt::has_hardware(codec)
}

#[cfg(target_os = "linux")]
fn has_hardware(codec: Codec) -> bool {
    linux::has_hardware(codec)
}

#[cfg(windows)]
fn hardware_encoder(
    codec: Codec,
    (w, h): (u32, u32),
    fps: u8,
    kbps: u32,
    gpu: Option<&GpuFrame>,
) -> Result<Box<dyn VideoEncoder>> {
    Ok(Box::new(mf::MfEncoder::new(codec, w, h, fps, kbps, gpu)?))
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

/// 缩放 + 编码。持有可复用的缩放缓冲区。
pub struct Encoder {
    inner: Box<dyn VideoEncoder>,
    /// 每条一个（见 [`resize_striped`]），缓冲区逐帧复用
    resizers: Vec<fir::Resizer>,
    scaled: Vec<u8>,
    src_w: u32,
    src_h: u32,
    fps: u8,
    max_short: u16,
    codec: Codec,
    /// 创建时画面来自哪一路 GPU 采集（[`GpuFrame::source`]）。采集重新打开了就重建：
    /// GPU 零拷贝的编码器只能处理创建时那个设备上的画面，内存里的编码器也趁这个机会试试 GPU 零拷贝
    source: Option<u64>,
    /// 直接编码 GPU 上的画面（GPU 零拷贝）
    gpu: bool,
    /// 创建时的显卡偏好代次；切换显卡后强制重建编码器
    gpu_gen: u64,
}

impl Encoder {
    /// 为 `frame` 这样的画面创建编码器：按"请求的格式硬件 → H.264 硬件 → OpenH264"顺序尝试。
    /// 画面在 GPU 上且 `allow_gpu` 时，硬件编码器先试 GPU 零拷贝（见模块说明）。
    ///
    /// 格式的优先级（AV1 > HEVC > H.264）由控制端按双方都支持的格式来选（见 [`available_codecs`]），
    /// 这里不自作主张改用别的高效格式：控制端不一定能解码，只有 H.264 是双方都一定支持的。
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
        let (w, h) = target_size(src_w, src_h, s.max_short);
        let gpu = frame.gpu.as_ref().filter(|_| allow_gpu);
        #[allow(unused_mut)]
        let mut inner: Option<Box<dyn VideoEncoder>> = None;

        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        if allow_hw {
            let probed = available_codecs();
            let mut order = vec![s.codec];
            if s.codec != Codec::H264 {
                order.push(Codec::H264);
            }
            for codec in order {
                if codec != Codec::H264
                    && (!probed.contains(&codec) || is_codec_blacklisted(codec))
                {
                    continue;
                }
                match hardware_encoder(codec, (w, h), s.fps, kbps, gpu) {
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
                Box::new(software::OpenH264Encoder::new(w, h, s.fps, kbps).context("OpenH264")?)
            }
        };
        let gpu = gpu.is_some() && inner.takes_gpu();
        let i = inner.info();
        let took_ms = started.elapsed().as_millis() as u64;
        info!(encoder = %i.name, hw = i.hardware, gpu, codec = ?i.codec, src_w, src_h, w, h, kbps, took_ms, "encoder created");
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
        })
    }

    /// 画面的尺寸、来源或需要重建编码器的参数发生变化时返回 false。
    pub fn compatible(&self, frame: &Frame, s: &QualitySettings) -> bool {
        self.src_w == frame.width
            && self.src_h == frame.height
            && self.source == frame.gpu.as_ref().map(GpuFrame::source)
            && self.fps == s.fps
            && self.max_short == s.max_short
            && self.codec == s.codec
            && self.gpu_gen == super::gpu::generation()
    }

    pub fn info(&self) -> &EncoderInfo {
        self.inner.info()
    }

    /// 画面不离开显卡（GPU 零拷贝）
    pub fn uses_gpu(&self) -> bool {
        self.gpu
    }

    pub fn set_bitrate(&mut self, kbps: u32) {
        self.inner.set_bitrate(kbps);
    }

    /// 见 [`VideoEncoder::ltr_slots`]
    pub fn ltr_slots(&self) -> u8 {
        self.inner.ltr_slots()
    }

    /// 见 [`VideoEncoder::set_ltr`]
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
        // 尺寸一致（或仅因奇数尺寸多出 1 像素）时直接使用原图，不缩放
        let crop_only = crop_only((frame.width, frame.height), (w, h));
        let bgra: &[u8] = if crop_only && frame.width == w {
            &data[..(w * h * 4) as usize]
        } else if crop_only {
            // 宽度为奇数：逐行裁掉最后一列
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

/// AV1 2 字节 Temporal Delimiter OBU（`obu_type=2`, `has_size=1`, `size=0`）
#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) const AV1_TEMPORAL_DELIMITER: [u8; 2] = [0x12, 0x00];

/// 在 Annex-B 码流中查找 NAL 类型（用于判断是否包含参数集 / 关键帧）。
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

/// 读取单个 AV1 OBU 头与长度，返回 `(obu_type, payload_len, next_offset)`。
#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) fn parse_av1_obu(data: &[u8], offset: usize) -> Option<(u8, usize, usize)> {
    let mut i = offset;
    let hdr = *data.get(i)?;
    i += 1;
    // AV1 spec §5.3.2: obu_forbidden_bit (MSB) 必须为 0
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
    // AV1 spec §4.10.5: leb128() 最多 8 字节，使用 u64 累加并限制在 u32::MAX 内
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

/// AV1 OBU 码流中是否包含完整且合法的 Sequence Header OBU（`obu_type == 1`）。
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

/// AV1 访问单元是否是带序列头的关键帧：先有非空 Sequence Header OBU（`obu_type == 1`），
/// 之后第一个帧 / 帧头 OBU（`obu_type == 6 | 3`）是 `KEY_FRAME`（不是 `show_existing_frame`）。
/// 只看有没有序列头和帧不够：编码器可以在每一帧前都重复序列头，帧本身却是帧间帧。
#[cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
pub(crate) fn av1_is_key_frame_with_sequence_header(data: &[u8]) -> bool {
    let mut i = 0usize;
    // Sequence Header 的 `reduced_still_picture_header`：为 1 时帧头里没有 frame_type，所有帧都是关键帧
    let mut reduced_still = None;
    while i < data.len() {
        let Some((obu_type, size, next)) = parse_av1_obu(data, i) else {
            return false;
        };
        let payload = &data[next - size..next];
        match obu_type {
            // seq_profile f(3)、still_picture f(1)、reduced_still_picture_header f(1)
            1 if size > 0 => reduced_still = Some(payload[0] & 0x08 != 0),
            3 | 6 if size > 0 => {
                // 帧在序列头之前：这个访问单元解码不了
                let Some(reduced) = reduced_still else {
                    return false;
                };
                // uncompressed_header()：show_existing_frame f(1)、frame_type f(2)（KEY_FRAME = 0）
                return reduced || (payload[0] & 0x80 == 0 && (payload[0] >> 5) & 0x03 == 0);
            }
            _ => {}
        }
        i = next;
    }
    false
}

/// 确保 AV1 帧以合法的 Temporal Delimiter OBU（`obu_type == 2`, `size == 0`）开头，
/// 兼容带多字节 LEB128 零长度编码的硬件编码器，不重复插入 TD OBU（已经有的话原样返回，不复制）。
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

/// 纯码流关键帧判断（用于 Linux GStreamer 与 Windows Media Foundation 冒烟检验）。
///
/// 只有同时包含随机访问点（IDR / IRAP / Sequence Header + 编码帧）与完整带内参数集时才返回 `true`。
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
        Codec::Unknown(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static BLACKLIST_TEST_LOCK: Mutex<()> = Mutex::new(());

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

    /// 分条缩放与整幅缩放逐像素相同（条与条之间没有接缝）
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
    fn software_h264() {
        assert_eq!(check(Codec::H264, false).as_deref(), Some("OpenH264"));
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    #[test]
    fn hardware_all() {
        let _guard = BLACKLIST_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for c in available_codecs() {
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
            parse_probe_args(&s(&["av1", "--luid", "0x0000000100020003", "--vendor", "10de"])).unwrap(),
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
        let _guard = BLACKLIST_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
        assert_eq!(available_codecs(), vec![Codec::H264]);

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
}
