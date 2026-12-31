use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airhand_link::debug::HostStreamMetrics;
use airhand_link::flow::Flow;
use airhand_link::host::{Outbox, SendError};
use airhand_link::refs::Plan;
use airhand_proto::media::{self, VideoHeader};
use airhand_proto::session::{Codec, HostMsg, Notice, QualitySettings};
use bytes::Bytes;
use tokio::sync::mpsc;
use tracing::{info, warn};

use super::capture::{self, Frame};
use super::cursor::{Reported, SharedCursor};
use super::encoder::{Encoder, LtrControl};
use super::pace::Pacer;

const REFINE_FRAMES: u8 = 8;
const REFINE_AFTER: Duration = Duration::from_millis(200);
const REFINE_DONE_BYTES: usize = 512;

pub(crate) fn empty_output_failed(empty_outputs: u32, force_key: bool) -> bool {
    (force_key && empty_outputs >= 6) || empty_outputs >= 8
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureAction {
    RetryOnCpu,
    BlacklistCodec(Codec),
    Recreate,
    CountH264Failure,
    RecreateSoftware,
}

pub(crate) fn classify_encoder_failure(
    codec: Codec,
    hardware: bool,
    uses_gpu: bool,
    never_output: bool,
    non_h264_failures: &mut u32,
) -> FailureAction {
    if uses_gpu {
        return FailureAction::RetryOnCpu;
    }
    if codec == Codec::AV1High || (hardware && codec != Codec::H264) {
        *non_h264_failures += 1;
        if never_output || *non_h264_failures >= 2 {
            *non_h264_failures = 0;
            return FailureAction::BlacklistCodec(codec);
        }
        return FailureAction::Recreate;
    }
    if hardware {
        return FailureAction::CountH264Failure;
    }
    FailureAction::RecreateSoftware
}

// RIV 的画布和视频层独立恢复，不把视频层故障记入普通编码器黑名单。
#[derive(Default)]
struct RivRecovery {
    failed_source: Option<u64>,
    hardware_failed: bool,
    lossless: bool,
}

impl RivRecovery {
    fn failed(&mut self, hardware: bool, source: Option<u64>) {
        if let Some(id) = source {
            self.failed_source = Some(id);
        } else if hardware {
            self.hardware_failed = true;
        } else {
            self.lossless = true;
        }
    }

    fn prepare(&self, settings: &mut QualitySettings, source: Option<u64>) -> (bool, bool) {
        if self.lossless {
            settings.riv_video_mask = 0;
        }
        (!self.hardware_failed, source.is_none() || source != self.failed_source)
    }
}

pub struct Pipeline {
    ctrl: Arc<Ctrl>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct Ctrl {
    display: u8,
    settings: Mutex<QualitySettings>,
    settings_ver: AtomicU64,
    force_key: AtomicBool,
    last_key: AtomicU32,
    stop: AtomicBool,
    flow: Arc<Flow>,
    metrics: Arc<HostStreamMetrics>,
    cursor: Arc<Mutex<SharedCursor>>,
}

pub struct Config {
    pub stream: u8,
    pub display: capture::Source,
    pub settings: QualitySettings,
    pub video: mpsc::Sender<Bytes>,
    pub out: Outbox,
    pub flow: Arc<Flow>,
    pub metrics: Arc<HostStreamMetrics>,
    pub cursor: Arc<Mutex<SharedCursor>>,
}

impl Pipeline {
    pub fn start(config: Config) -> Self {
        debug_assert!(!config.settings.video_paused);
        let Config {
            stream,
            display,
            settings,
            video,
            out,
            flow,
            metrics,
            cursor,
        } = config;
        let display_index = display.index();
        metrics.set_config(display_index, settings.fps);
        let ctrl = Arc::new(Ctrl {
            display: display_index,
            settings: Mutex::new(settings),
            settings_ver: AtomicU64::new(0),
            force_key: AtomicBool::new(true),
            last_key: AtomicU32::new(0),
            stop: AtomicBool::new(false),
            flow,
            metrics,
            cursor,
        });
        let c = ctrl.clone();
        let thread = std::thread::Builder::new()
            .name(format!("airhand-encoder-{stream}"))
            .spawn(move || run(c, stream, display, video, out))
            .expect("spawn encoder");
        Self {
            ctrl,
            thread: Some(thread),
        }
    }

    pub fn update_settings(&self, s: QualitySettings) {
        debug_assert!(!s.video_paused);
        self.ctrl.metrics.set_config(self.ctrl.display, s.fps);
        *self.ctrl.settings.lock().unwrap() = s;
        self.ctrl.settings_ver.fetch_add(1, Ordering::Release);
    }

    pub fn request_keyframe(&self, after: Option<u32>) {
        let sent = self.ctrl.last_key.load(Ordering::Acquire);
        if let Some(after) = after
            && sent != 0
            && sent.wrapping_sub(after) as i32 > 0
        {
            return;
        }
        self.ctrl.force_key.store(true, Ordering::Release);
    }

    pub async fn stop(mut self) {
        self.ctrl.stop.store(true, Ordering::Release);
        self.ctrl.flow.wake();
        if let Some(thread) = self.thread.take() {
            let _ = tokio::task::spawn_blocking(move || thread.join()).await;
        }
    }

    /// 暂停或不再看这一路：先等编码线程退出（释放采集订阅），再清在途帧，
    /// 否则最后一帧可能在清空后才记账，触发确认超时。保留序号，恢复时新管线从关键帧开始。
    pub async fn suspend(slot: &mut Option<Self>) {
        if let Some(p) = slot.take() {
            let flow = p.ctrl.flow.clone();
            p.stop().await;
            flow.stopped();
        }
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.ctrl.stop.store(true, Ordering::Release);
        self.ctrl.flow.wake();
    }
}

fn send_cancellable(out: &mpsc::Sender<Bytes>, stop: &AtomicBool, mut bytes: Bytes) -> bool {
    loop {
        if stop.load(Ordering::Acquire) {
            return false;
        }
        match out.try_send(bytes) {
            Ok(()) => return true,
            Err(mpsc::error::TrySendError::Closed(_)) => return false,
            Err(mpsc::error::TrySendError::Full(b)) => {
                bytes = b;
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

fn send_msg_cancellable(out: &Outbox, stop: &AtomicBool, msg: &HostMsg) -> bool {
    let msg = Outbox::encode(msg);
    loop {
        if stop.load(Ordering::Acquire) {
            return false;
        }
        match out.send_encoded(msg.clone()) {
            Ok(()) => return true,
            Err(SendError::Closed | SendError::TooLarge) => return false,
            Err(SendError::Full) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

fn drop_encoder(enc: &mut Option<Encoder>) {
    let started = Instant::now();
    *enc = None;
    let took = started.elapsed();
    if took > Duration::from_millis(500) {
        warn!(
            took_ms = took.as_millis() as u64,
            "closing the encoder took long"
        );
    }
}

fn run(
    ctrl: Arc<Ctrl>,
    stream: u8,
    screen: capture::Source,
    video: mpsc::Sender<Bytes>,
    out: Outbox,
) {
    capture::raise_priority();
    // 先读版本，避免恢复时紧跟着的画质更新落在读设置和读版本之间而被漏掉。
    let mut ver = ctrl.settings_ver.load(Ordering::Acquire);
    let mut settings = *ctrl.settings.lock().unwrap();
    let mut draw = settings.draw_cursor;
    let mut sub = screen.subscribe(settings.fps, settings.max_short, draw);
    let mut recovery = sub.recovery();
    ctrl.flow.set_recovery_waker(recovery.clone().into());
    let mut enc: Option<Encoder> = None;
    let mut riv_recovery = RivRecovery::default();
    let mut hw_failures = 0u32;
    let mut gpu_failures = 0u32;
    let mut non_h264_failures = 0u32;
    let mut empty_outputs = 0u32;
    let mut encoded_any_for_current = false;
    let mut local_blacklisted: Vec<Codec> = Vec::new();
    let mut gpu_gen = super::gpu::generation();
    let (mut frame_seq, mut cursor_seq, mut shape_seq) = (0u64, 0u64, 0u64);
    let mut cursor_pending = false;
    let mut last_frame: Option<Arc<Frame>> = None;
    let mut pacer = Pacer::new(settings.fps);
    ctrl.flow
        .set_target(settings.bitrate_kbps, settings.adaptive);
    let mut reported_error: Option<String> = None;
    let mut refine_left = 0u8;
    let mut refine_due = Instant::now();
    info!(
        stream,
        screen = sub.index(),
        ?settings,
        "encoding pipeline started"
    );

    let send = |msg: &HostMsg| send_msg_cancellable(&out, &ctrl.stop, msg);
    let notice = |n: Notice| send(&HostMsg::Notice(Some(n)));

    while !ctrl.stop.load(Ordering::Acquire) {
        let cur_gpu_gen = super::gpu::generation();
        if cur_gpu_gen != gpu_gen {
            gpu_gen = cur_gpu_gen;
            riv_recovery = RivRecovery::default();
            hw_failures = 0;
            gpu_failures = 0;
            non_h264_failures = 0;
            empty_outputs = 0;
            encoded_any_for_current = false;
            local_blacklisted.clear();
            enc = None;
            ctrl.force_key.store(true, Ordering::Release);
            info!(
                gpu_gen,
                "encoding GPU preference changed, recreating encoder"
            );
        }
        let v = ctrl.settings_ver.load(Ordering::Acquire);
        if v != ver {
            ver = v;
            let prev_short = settings.max_short;
            let prev_codec = settings.codec;
            let prev_mask = settings.riv_video_mask;
            settings = *ctrl.settings.lock().unwrap();
            if settings.codec != prev_codec || settings.riv_video_mask != prev_mask {
                riv_recovery = RivRecovery::default();
            }
            if settings.codec != prev_codec {
                // An explicit switch starts a new attempt, including after a hardware fallback.
                local_blacklisted.retain(|codec| *codec != settings.codec);
                super::encoder::retry_codec(settings.codec);
                hw_failures = 0;
                non_h264_failures = 0;
                empty_outputs = 0;
                gpu_failures = 0;
            }
            let resized = cfg!(target_os = "macos") && settings.max_short != prev_short;
            if resized {
                sub.set_max_short(settings.max_short);
                ctrl.force_key.store(true, Ordering::Release);
                refine_left = 0;
            }
            if settings.draw_cursor != draw {
                draw = settings.draw_cursor;
                if !sub.try_set_draw(draw) {
                    info!(
                        max_short = settings.max_short,
                        draw,
                        "switching the capture"
                    );
                    sub = screen.subscribe(settings.fps, settings.max_short, draw);
                    recovery = sub.recovery();
                    ctrl.flow.set_recovery_waker(recovery.clone().into());
                }
                (frame_seq, cursor_seq, shape_seq) = (0, 0, 0);
                last_frame = None;
                refine_left = 0;
            }
            sub.set_fps(settings.fps);
            pacer.set_fps(settings.fps);
            ctrl.flow
                .set_target(settings.bitrate_kbps, settings.adaptive);
            if let Some(e) = &mut enc {
                e.set_bitrate(ctrl.flow.bitrate_kbps());
                e.set_fps(settings.fps);
                if let Some(f) = &last_frame
                    && !e.compatible(f, &settings)
                {
                    ctrl.force_key.store(true, Ordering::Release);
                }
            }
            info!(?settings, "quality settings updated");
        }

        let wait = if refine_left > 0 {
            refine_due
                .saturating_duration_since(Instant::now())
                .clamp(Duration::from_millis(1), Duration::from_millis(40))
        } else {
            Duration::from_millis(40)
        };
        let slot = sub.slot();
        let (fs, cs) = slot.wait_interruptible(frame_seq, cursor_seq, wait, draw, || {
            recovery.take() || ctrl.stop.load(Ordering::Acquire)
        });
        if ctrl.stop.load(Ordering::Acquire) {
            break;
        }

        if cs > cursor_seq {
            cursor_seq = cs;
            cursor_pending = true;
        }
        if cursor_pending {
            let c = slot.cursor();
            let shape = match &c.shape {
                Some(s) if c.shape_seq > shape_seq => Some(s.as_ref()),
                _ => None,
            };
            let reported =
                ctrl.cursor
                    .lock()
                    .unwrap()
                    .report(stream, c.here, &out, c.visibility, shape);
            match reported {
                Ok(Reported::Sent) => {
                    shape_seq = c.shape_seq;
                    cursor_pending = false;
                }
                Ok(Reported::Ignored) => {
                    shape_seq = 0;
                    cursor_pending = false;
                }
                Err(e) => {
                    if matches!(e, SendError::Closed | SendError::TooLarge) {
                        break;
                    }
                }
            }
        }

        let force = ctrl.force_key.load(Ordering::Acquire);
        if fs <= frame_seq {
            if let Some(err) = slot.error()
                && reported_error.as_ref() != Some(&err)
            {
                if !notice(Notice::CaptureFailed {
                    detail: err.clone(),
                }) {
                    break;
                }
                reported_error = Some(err);
            }
            let refine = refine_left > 0 && Instant::now() >= refine_due;
            let recover = ctrl.flow.recovering();
            if !((force || refine || recover) && last_frame.is_some()) {
                continue;
            }
        } else if reported_error.take().is_some() && !notice(Notice::CaptureRecovered) {
            break;
        }

        let wait = pacer.wait(Instant::now());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        let wait0 = Instant::now();
        while !ctrl
            .flow
            .wait_window(settings.fps, &ctrl.stop, Duration::from_millis(50))
        {
            if ctrl.stop.load(Ordering::Acquire) {
                return;
            }
        }
        let window_wait_ms = wait0.elapsed().as_secs_f64() * 1000.0;
        let (frame, fresh) = match slot.try_newer(frame_seq, draw) {
            Some((s, f)) => {
                frame_seq = s;
                (f, true)
            }
            None => match &last_frame {
                Some(f) => (f.clone(), false),
                None => continue,
            },
        };
        let started = Instant::now();
        let capture_wait_ms = fresh.then(|| {
            started
                .saturating_duration_since(frame.captured)
                .as_secs_f64()
                * 1000.0
        });
        pacer.done(if fresh { frame.captured } else { started });

        let mut force = ctrl.force_key.swap(false, Ordering::AcqRel);
        let mut effective_settings = settings;
        let source = frame.gpu.as_ref().map(|g| g.source());
        let (allow_hw, allow_gpu) = if settings.codec == Codec::Riv {
            riv_recovery.prepare(&mut effective_settings, source)
        } else {
            (hw_failures < 3, gpu_failures < 2)
        };
        if local_blacklisted.contains(&effective_settings.codec) {
            effective_settings.codec = Codec::H264;
        }
        if !enc
            .as_ref()
            .is_some_and(|e| e.compatible(&frame, &effective_settings))
        {
            drop_encoder(&mut enc);
            empty_outputs = 0;
            encoded_any_for_current = false;
            match Encoder::new(
                &frame,
                &effective_settings,
                ctrl.flow.bitrate_kbps(),
                allow_hw,
                allow_gpu,
                stream == 0,
            ) {
                Ok(e) => {
                    let mut info = e.info().clone();
                    info.stream = stream;
                    ctrl.metrics.set_encoder(
                        format!("{:?}", info.codec).to_ascii_lowercase(),
                        info.name.clone(),
                        info.hardware,
                        info.width,
                        info.height,
                    );
                    if !send(&HostMsg::Encoder(info)) {
                        break;
                    }
                    enc = Some(e);
                    force = true;
                }
                Err(e) => {
                    warn!("can't create the encoder: {e:#}");
                    ctrl.force_key.store(true, Ordering::Release);
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
            }
        }
        let e = enc.as_mut().unwrap();
        e.set_bitrate(ctrl.flow.bitrate_kbps());
        let plan = ctrl.flow.plan(e.ltr_slots());
        force |= plan.key;
        let plan = if force {
            Plan {
                key: true,
                ..Plan::default()
            }
        } else {
            if plan.mark.is_some() || plan.recover.is_some() {
                e.set_ltr(LtrControl {
                    mark: plan.mark,
                    recover: plan.recover,
                });
            }
            plan
        };

        if fresh || force {
            refine_left = if e.info().codec == Codec::Riv { 1 } else { REFINE_FRAMES };
            refine_due = started + REFINE_AFTER;
        } else {
            if !e.request_refinement() {
                refine_left = 0;
                continue;
            }
            refine_left = refine_left.saturating_sub(1);
        }
        let encode_t0 = Instant::now();
        match e.encode(&frame, force) {
            Ok(Some(ef)) => {
                let encode_ms = encode_t0.elapsed().as_secs_f64() * 1000.0;
                empty_outputs = 0;
                encoded_any_for_current = true;
                if e.info().codec != Codec::H264 {
                    non_h264_failures = 0;
                }
                if ctrl.stop.load(Ordering::Acquire) {
                    break;
                }
                let size = media::VIDEO_HEADER_LEN + ef.data.len();
                if size > media::MAX_VIDEO_PACKET {
                    notice(Notice::CaptureFailed {
                        detail: "encoded frame exceeds the video budget".into(),
                    });
                    break;
                }
                let room_t0 = Instant::now();
                while !ctrl
                    .flow
                    .wait_room(size, &ctrl.stop, Duration::from_millis(50))
                {
                    if ctrl.stop.load(Ordering::Acquire) {
                        return;
                    }
                }
                let flow_wait_ms = window_wait_ms + room_t0.elapsed().as_secs_f64() * 1000.0;
                let (seq, reference) = ctrl.flow.sent_frame(size, ef.key, plan, ef.ltr);
                if ef.key {
                    ctrl.last_key.store(seq, Ordering::Release);
                }
                let info = e.info();
                let len = ef.data.len();
                if !fresh && !force && len < REFINE_DONE_BYTES {
                    refine_left = 0;
                }
                let header = VideoHeader {
                    seq,
                    stream,
                    key: ef.key,
                    codec: info.codec,
                    width: info.width as u16,
                    height: info.height as u16,
                    capture_us: super::clock::us(if fresh { frame.captured } else { started }),
                    reference,
                };
                let packet = Bytes::from(media::frame(&header.encode(), &[&ef.data]));
                let send_t0 = Instant::now();
                if !send_cancellable(&video, &ctrl.stop, packet) {
                    ctrl.flow.discard(seq);
                    break;
                }
                let send_queue_ms = send_t0.elapsed().as_secs_f64() * 1000.0;
                ctrl.metrics.record_frame(
                    capture_wait_ms,
                    encode_ms,
                    flow_wait_ms,
                    send_queue_ms,
                    len,
                );
            }
            Ok(None) if !force && e.info().codec == Codec::Riv => continue,
            Ok(None) => {
                empty_outputs += 1;
                if force {
                    ctrl.force_key.store(true, Ordering::Release);
                }
                if empty_output_failed(empty_outputs, force) {
                    let failed_codec = e.info().codec;
                    let uses_gpu = e.uses_gpu();
                    let hardware = e.info().hardware;
                    warn!(
                        ?failed_codec,
                        gpu = uses_gpu,
                        empty_outputs,
                        force,
                        "encoder repeatedly returned empty output, recreating the encoder"
                    );
                    if failed_codec == Codec::Riv {
                        riv_recovery.failed(hardware, source.filter(|_| uses_gpu));
                    } else {
                        match classify_encoder_failure(
                            failed_codec,
                            hardware,
                            uses_gpu,
                            !encoded_any_for_current,
                            &mut non_h264_failures,
                        ) {
                            FailureAction::RetryOnCpu => gpu_failures += 1,
                            FailureAction::BlacklistCodec(c) => {
                                if !local_blacklisted.contains(&c) {
                                    local_blacklisted.push(c);
                                }
                                if stream == 0 {
                                    super::encoder::blacklist_codec(c);
                                }
                                gpu_failures = 0;
                            }
                            FailureAction::CountH264Failure => hw_failures += 1,
                            FailureAction::Recreate | FailureAction::RecreateSoftware => {}
                        }
                    }
                    drop_encoder(&mut enc);
                    empty_outputs = 0;
                    encoded_any_for_current = false;
                    ctrl.force_key.store(true, Ordering::Release);
                }
            }
            Err(err) => {
                let failed_codec = e.info().codec;
                let uses_gpu = e.uses_gpu();
                let hardware = e.info().hardware;
                warn!(
                    ?failed_codec,
                    gpu = uses_gpu,
                    "encoding failed, recreating the encoder: {err:#}"
                );
                if failed_codec == Codec::Riv {
                    riv_recovery.failed(hardware, source.filter(|_| uses_gpu));
                } else {
                    match classify_encoder_failure(
                        failed_codec,
                        hardware,
                        uses_gpu,
                        !encoded_any_for_current,
                        &mut non_h264_failures,
                    ) {
                        FailureAction::RetryOnCpu => gpu_failures += 1,
                        FailureAction::BlacklistCodec(c) => {
                            if !local_blacklisted.contains(&c) {
                                local_blacklisted.push(c);
                            }
                            if stream == 0 {
                                super::encoder::blacklist_codec(c);
                            }
                            gpu_failures = 0;
                        }
                        FailureAction::CountH264Failure => hw_failures += 1,
                        FailureAction::Recreate | FailureAction::RecreateSoftware => {}
                    }
                }
                drop_encoder(&mut enc);
                empty_outputs = 0;
                encoded_any_for_current = false;
                ctrl.force_key.store(true, Ordering::Release);
            }
        }
        last_frame = Some(frame);
    }
    info!(stream, screen = sub.index(), "encoding pipeline stopped");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stopping_encoder_interrupts_a_full_output_queue() {
        let (tx, _rx) = mpsc::channel(1);
        tx.try_send(Bytes::from_static(b"old")).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread =
            std::thread::spawn(move || send_cancellable(&tx, &flag, Bytes::from_static(b"new")));
        stop.store(true, Ordering::Release);
        assert!(!thread.join().unwrap());
    }

    #[test]
    fn control_messages_wait_for_room_or_stop() {
        use airhand_link::host::queue;
        use airhand_proto::session::Notice;
        let (out, mut control, _bulk) = queue::channel();
        let n = HostMsg::Notice(Some(Notice::NoDisplays));
        while out.send(&n).is_ok() {}
        let stop = Arc::new(AtomicBool::new(false));
        let (o, s) = (out.clone(), stop.clone());
        let waiting = std::thread::spawn(move || send_msg_cancellable(&o, &s, &n));
        std::thread::sleep(Duration::from_millis(30));
        assert!(!waiting.is_finished());
        assert!(control.try_recv().is_some());
        assert!(waiting.join().unwrap());

        let n = HostMsg::Notice(Some(Notice::NoDisplays));
        let (o, s) = (out.clone(), stop.clone());
        let waiting = std::thread::spawn(move || send_msg_cancellable(&o, &s, &n));
        std::thread::sleep(Duration::from_millis(30));
        stop.store(true, Ordering::Release);
        assert!(!waiting.join().unwrap());

        drop(control);
        stop.store(false, Ordering::Release);
        assert!(!send_msg_cancellable(&out, &stop, &HostMsg::Notice(None)));
    }

    #[test]
    fn empty_output_triggers_failure_at_thresholds() {
        assert!(!empty_output_failed(1, true));
        assert!(!empty_output_failed(5, true));
        assert!(empty_output_failed(6, true));
        assert!(!empty_output_failed(7, false));
        assert!(empty_output_failed(8, false));
    }

    #[test]
    fn riv_falls_back_per_source_then_to_software_and_lossless() {
        let mut state = RivRecovery::default();
        let mut q = QualitySettings { codec: Codec::Riv, riv_video_mask: 28, ..Default::default() };
        state.failed(true, Some(12));
        assert_eq!(state.prepare(&mut q, Some(12)), (true, false));
        assert_eq!(state.prepare(&mut q, Some(13)), (true, true));
        state.failed(true, None);
        assert_eq!(state.prepare(&mut q, None), (false, true));
        assert_eq!(q.riv_video_mask, 28);
        state.failed(false, None);
        state.prepare(&mut q, None);
        assert_eq!((q.codec, q.riv_video_mask), (Codec::Riv, 0));
    }

    #[test]
    fn encoder_failure_isolation_between_codecs() {
        let mut non_h264 = 0;
        assert_eq!(
            classify_encoder_failure(Codec::AV1, true, true, true, &mut non_h264),
            FailureAction::RetryOnCpu
        );
        assert_eq!(non_h264, 0);

        assert_eq!(
            classify_encoder_failure(Codec::AV1, true, false, true, &mut non_h264),
            FailureAction::BlacklistCodec(Codec::AV1)
        );
        assert_eq!(non_h264, 0);

        assert_eq!(
            classify_encoder_failure(Codec::H265, true, false, false, &mut non_h264),
            FailureAction::Recreate
        );
        assert_eq!(non_h264, 1);
        assert_eq!(
            classify_encoder_failure(Codec::H265, true, false, false, &mut non_h264),
            FailureAction::BlacklistCodec(Codec::H265)
        );
        assert_eq!(non_h264, 0);

        assert_eq!(
            classify_encoder_failure(Codec::H264, true, false, true, &mut non_h264),
            FailureAction::CountH264Failure
        );
        assert_eq!(
            classify_encoder_failure(Codec::H264, false, false, false, &mut non_h264),
            FailureAction::RecreateSoftware
        );
    }
}
