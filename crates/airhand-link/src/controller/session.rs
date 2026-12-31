use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::receiver::{FromHost, HostReceiver};
use crate::audio::Bundler;
use crate::merge::Video;
use crate::paths::{DatagramSender, Paths};
use crate::secure::Sealer;
use crate::transport::write_lane;
use airhand_proto::media::{self, VideoHeader};
use airhand_proto::session::{
    AppWindow, ApplicationState, ByeReason, Codec, ControllerDatagram, ControllerMsg, DirectOffer,
    DisplayInfo, GamepadSupport, HostMsg, MAX_GAMEPADS, MicState, Notice, Platform, PrivacyState,
    REPORT_EVERY, SystemAction, VideoReport,
};
use airhand_proto::terminal::{MAX_INPUT, TermError, TermEvent, TermRequest};
use airhand_proto::{MAX_STREAMS, datagram};
use anyhow::Result;
use bytes::Bytes;
use quinn::SendStream;
use serde::Serialize;
use tokio::sync::{mpsc, watch};
use tracing::{debug, info, warn};

use super::{CLIPBOARD_POLL, Clip, ClipboardSync, send_clipboard};
use crate::Problem;
use crate::clock::now_us;
use crate::files::{Files, LocalFs, RemoteOffer};
use crate::tasks::OwnedTask;
use airhand_proto::files::{FileEntry, FileError};

const HOST_TIMEOUT: Duration = Duration::from_secs(20);
const ACK_REPEAT: Duration = Duration::from_millis(30);
const ACK_REPEATS: u8 = 3;
const MAX_PARTIAL_TERMS: usize = 64;

pub(super) struct Feedback {
    out: DatagramSender,
    acks: std::sync::Mutex<Vec<AckState>>,
    acked: tokio::sync::Notify,
}

impl Feedback {
    pub fn new(out: DatagramSender) -> Self {
        Self {
            out,
            acks: std::sync::Mutex::new(
                (0..MAX_STREAMS)
                    .map(|stream| AckState { stream, last: None })
                    .collect(),
            ),
            acked: tokio::sync::Notify::new(),
        }
    }

    pub fn ack(&self, stream: u8, seq: u32, arrived: u64) {
        let m = self
            .acks
            .lock()
            .unwrap()
            .get_mut(stream as usize)
            .and_then(|a| a.ack(seq, arrived, Instant::now()));
        if let Some(m) = m {
            self.out.send(&m);
            self.acked.notify_one();
        }
    }

    async fn run_repeats(&self) {
        loop {
            let notified = self.acked.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let idle = !self.acks.lock().unwrap().iter().any(AckState::repeating);
            if idle {
                notified.await;
            }
            tokio::time::sleep(ACK_REPEAT).await;
            self.repeat();
        }
    }

    fn repeat(&self) {
        let now = Instant::now();
        let repeats: Vec<_> = self
            .acks
            .lock()
            .unwrap()
            .iter_mut()
            .filter_map(|a| a.repeat(now))
            .collect();
        for m in repeats {
            self.out.send(&m);
        }
    }

    fn lost(&self, stream: u8, decoded: u32) {
        self.out.send(&ControllerDatagram::Lost { decoded, stream });
    }

    fn report(&self, stream: u8, report: VideoReport) {
        self.out
            .send(&ControllerDatagram::Report { report, stream });
    }

    fn ping(&self) {
        self.out.send(&ControllerDatagram::Ping { t: now_us() });
        let last: Vec<_> = self
            .acks
            .lock()
            .unwrap()
            .iter()
            .filter_map(AckState::last)
            .collect();
        for m in last {
            self.out.send(&m);
        }
    }
}

#[derive(Default)]
struct AckState {
    stream: u8,
    last: Option<LastAck>,
}

#[derive(Clone, Copy)]
struct LastAck {
    stream: u8,
    seq: u32,
    arrived: u64,
    at: Instant,
    left: u8,
}

impl LastAck {
    fn msg(&self) -> ControllerDatagram {
        ControllerDatagram::Ack {
            seq: self.seq,
            arrived: self.arrived,
            stream: self.stream,
        }
    }
}

impl AckState {
    fn ack(&mut self, seq: u32, arrived: u64, now: Instant) -> Option<ControllerDatagram> {
        if self
            .last
            .is_some_and(|l| seq.wrapping_sub(l.seq) as i32 <= 0)
        {
            return None;
        }
        let l = LastAck {
            stream: self.stream,
            seq,
            arrived,
            at: now,
            left: ACK_REPEATS,
        };
        self.last = Some(l);
        Some(l.msg())
    }

    fn repeat(&mut self, now: Instant) -> Option<ControllerDatagram> {
        let l = self.last.as_mut()?;
        if l.left == 0 || now.saturating_duration_since(l.at) < ACK_REPEAT {
            return None;
        }
        l.left -= 1;
        l.at = now;
        Some(l.msg())
    }

    fn last(&self) -> Option<ControllerDatagram> {
        self.last.map(|l| l.msg())
    }

    fn repeating(&self) -> bool {
        self.last.is_some_and(|l| l.left > 0)
    }
}

pub trait SessionUi: Send + Sync + 'static {
    /// Dedicated desktop file manager. Clipboard mirroring remains disabled.
    fn file_panel(&self) -> bool {
        false
    }

    /// 本进程的播放器可以直接接收已校验、排好序的视频包（不得在这里等解码）。
    /// 接收后由会话立即确认；未接管时原封不动地退回，仍走 `packet` 和界面的确认。
    fn native_video(&self, _header: &VideoHeader, packet: Vec<u8>) -> Result<(), Vec<u8>> {
        Err(packet)
    }

    fn packet(&self, packet: Vec<u8>) -> Result<(), UiClosed>;
    fn event(&self, event: SessionEvent) -> Result<(), UiClosed>;
}

#[derive(Debug, Clone, Copy)]
pub struct UiClosed;

#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SessionEvent {
    Hello {
        hostname: String,
        os: String,
        version: String,
        displays: Vec<DisplayInfo>,
        current: u8,
        shown: Vec<u8>,
        max_streams: u8,
        codecs: Vec<Codec>,
        platform: Platform,
        touch: bool,
        actions: Vec<SystemAction>,
    },
    Encoder {
        stream: u8,
        codec: Codec,
        name: String,
        hardware: bool,
        width: u32,
        height: u32,
    },
    Displays {
        displays: Vec<DisplayInfo>,
        current: u8,
        shown: Vec<u8>,
    },
    Applications {
        state: ApplicationState,
        windows: Vec<AppWindow>,
        first_seq: u32,
    },
    Stats {
        fps: f32,
        kbps: f32,
        rtt_ms: Option<f32>,
        jitter_ms: Option<f32>,
        stall_pct: f32,
        width: u16,
        height: u16,
        frames: u64,
        direct: bool,
        route: Option<RouteStats>,
    },
    Notice { notice: NoticeView },
    Clipboard { text: String },
    ClipboardFiles { clip: u32, items: Vec<FileEntry> },
    FileError { name: String, error: FileError },
    Mic {
        state: MicState,
        detail: Option<String>,
    },
    Camera {
        generation: u32,
        state: airhand_proto::session::CameraState,
    },
    Annotation { generation: u32 },
    /// 本会话请求静音被控端的状态；不支持时不发
    HostMute { on: bool, failed: bool },
    Privacy {
        state: PrivacyState,
        detail: Option<String>,
    },
    VirtualDisplay {
        state: airhand_proto::session::VirtualDisplayState,
        display: Option<u8>,
        width: u32,
        height: u32,
        detail: Option<String>,
    },
    Unlock {
        state: airhand_proto::session::UnlockState,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    Gamepad {
        state: GamepadSupport,
        detail: Option<String>,
    },
    Rumble { pad: u8, large: u8, small: u8 },
    TerminalOpened {
        term: u32,
        token: String,
        offset: u64,
        resumed: bool,
    },
    TerminalOutput { term: u32, data: String, bytes: u32 },
    TerminalExited { term: u32, code: Option<i32> },
    TerminalFailed {
        term: u32,
        error: TermError,
        detail: Option<String>,
    },
    NativeDecodeFailed {
        codec: airhand_proto::session::Codec,
        reason: String,
    },
    Closed { reason: Problem, retry: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum NoticeView {
    NoDisplays,
    Wayland,
    CaptureFailed {
        detail: String,
    },
    /// 不显示：撤下之前的 `captureFailed`
    CaptureRecovered,
    AudioFailed {
        detail: String,
    },
    /// 不显示：撤下之前的 `audioFailed`
    AudioRecovered,
    /// 两项都为 false 表示权限已经全部授予，控制台撤下之前的权限提示
    MissingPermissions {
        screen: bool,
        input: bool,
    },
    /// 对方 Mac 用 Wi-Fi 联网、AWDL（隔空投送等用的 Wi-Fi 直连）开着，画面可能周期性地卡一下。
    /// `active` 为 false 表示不再是这样了，控制台撤下之前的提示
    Awdl {
        active: bool,
    },
    /// 对方电脑（Windows）被标记成了 Windows To Go，系统不给用硬件编码器，画面只能软件编码
    WindowsToGo,
}

impl From<Notice> for NoticeView {
    fn from(n: Notice) -> Self {
        match n {
            Notice::NoDisplays => NoticeView::NoDisplays,
            Notice::Wayland => NoticeView::Wayland,
            Notice::CaptureFailed { detail } => NoticeView::CaptureFailed { detail },
            Notice::CaptureRecovered => NoticeView::CaptureRecovered,
            Notice::AudioFailed { detail } => NoticeView::AudioFailed { detail },
            Notice::AudioRecovered => NoticeView::AudioRecovered,
            Notice::MissingPermissions { screen, input } => {
                NoticeView::MissingPermissions { screen, input }
            }
            Notice::Awdl { active } => NoticeView::Awdl { active },
            Notice::WindowsToGo => NoticeView::WindowsToGo,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteStats {
    family: &'static str,
    kind: &'static str,
    standby: Option<&'static str>,
    lost_pct: Option<f64>,
    transport_ms: f64,
}

fn family(conn: &quinn::Connection) -> &'static str {
    if conn.remote_address().ip().to_canonical().is_ipv6() { "IPv6" } else { "IPv4" }
}

impl RouteStats {
    fn read(paths: &Paths, direct: bool) -> Option<Self> {
        let (conn, kind, standby) = if direct {
            (paths.direct()?, paths.active_direct_kind()?.label(), paths.alt_direct().map(|(c, _)| family(&c)))
        } else {
            (paths.relay().clone(), "relay", paths.direct().as_ref().map(family))
        };
        let path = conn.stats().path;
        Some(Self {
            family: family(&conn), kind, standby,
            lost_pct: (path.sent_packets > 0).then(|| 100.0 * path.lost_packets as f64 / path.sent_packets as f64),
            transport_ms: conn.rtt().as_secs_f64() * 1000.0,
        })
    }
}

pub(super) struct Stats {
    frames: [u32; MAX_STREAMS as usize],
    bytes: usize,
    total: u64,
    w: u16,
    h: u16,
    rtt: Option<f32>,
    min_rtt: Option<f32>,
    last_rtt_sample: Option<f32>,
    jitter: Option<f32>,
    reported: u32,
    stalled: u32,
    skipped: u32,
    total_skipped: u64,
    stall_pct: f32,
    last_fps: f32,
    last_kbps: f32,
    last_msg: Instant,
    started_at: Instant,
    direct: bool,
}

impl Default for Stats {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            frames: [0; MAX_STREAMS as usize],
            bytes: 0,
            total: 0,
            w: 0,
            h: 0,
            rtt: None,
            min_rtt: None,
            last_rtt_sample: None,
            jitter: None,
            reported: 0,
            stalled: 0,
            skipped: 0,
            total_skipped: 0,
            stall_pct: 0.0,
            last_fps: 0.0,
            last_kbps: 0.0,
            last_msg: now,
            started_at: now,
            direct: false,
        }
    }
}

pub(super) struct StatsSnapshot {
    pub uptime_secs: u64,
    pub fps: f64,
    pub kbps: f64,
    pub rtt_ms: Option<f64>,
    pub min_rtt_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub stall_pct: f64,
    pub width: u16,
    pub height: u16,
    pub total_frames: u64,
    pub skipped_frames: u64,
    pub direct: bool,
}

impl Stats {
    fn finish_interval(&mut self, elapsed: Duration) {
        let dt = elapsed.as_secs_f32().max(0.001);
        self.stall_pct = stall_share(self.stall_pct, self.reported, self.stalled + self.skipped);
        self.last_fps = self.frames.iter().copied().max().unwrap_or(0) as f32 / dt;
        self.last_kbps = self.bytes as f32 * 8.0 / 1000.0 / dt;
        self.frames = [0; MAX_STREAMS as usize];
        self.bytes = 0;
        self.reported = 0;
        self.stalled = 0;
        self.skipped = 0;
    }

    fn event(&mut self, direct: bool, route: Option<RouteStats>) -> SessionEvent {
        self.direct = direct;
        SessionEvent::Stats {
            fps: self.last_fps,
            kbps: self.last_kbps,
            rtt_ms: self.rtt,
            jitter_ms: self.jitter,
            stall_pct: self.stall_pct,
            width: self.w,
            height: self.h,
            frames: self.total,
            route,
            direct,
        }
    }

    pub(super) fn snapshot(&self) -> StatsSnapshot {
        StatsSnapshot {
            uptime_secs: self.started_at.elapsed().as_secs(),
            fps: self.last_fps as f64,
            kbps: self.last_kbps as f64,
            rtt_ms: self.rtt.map(f64::from),
            min_rtt_ms: self.min_rtt.map(f64::from),
            jitter_ms: self.jitter.map(f64::from),
            stall_pct: self.stall_pct as f64,
            width: self.w,
            height: self.h,
            total_frames: self.total,
            skipped_frames: self.total_skipped,
            direct: self.direct,
        }
    }
}

fn stall_share(prev: f32, frames: u32, hit: u32) -> f32 {
    let total = frames.max(hit);
    let now = if total == 0 {
        0.0
    } else {
        hit as f32 * 100.0 / total as f32
    };
    let v = prev * 0.5 + now * 0.5;
    if v < 0.05 { 0.0 } else { v }
}

pub(super) fn arrivals() -> Vec<Arrivals> {
    (0..MAX_STREAMS).map(|_| Arrivals::default()).collect()
}

#[derive(Default)]
pub(super) struct Arrivals {
    pending: VecDeque<(u32, u64)>,
    last: u32,
}

impl Arrivals {
    const MAX: usize = 128;

    fn record(&mut self, seq: u32, at: u64) {
        if self.pending.len() == Self::MAX {
            self.pending.pop_front();
        }
        self.pending.push_back((seq, at));
        self.last = seq;
    }
    /// 原生接收时直接累积确认，覆盖接管前还在等界面确认的帧。请求关键帧仍然需要 last。
    fn native_ack(&mut self, seq: u32) {
        self.pending.clear();
        self.last = seq;
    }


    pub(super) fn take(&mut self, seq: u32) -> Option<u64> {
        let at = self.pending.iter().find(|(s, _)| *s == seq)?.1;
        self.pending.retain(|(s, _)| s.wrapping_sub(seq) as i32 > 0);
        Some(at)
    }

    pub(super) fn last(&self) -> u32 {
        self.last
    }
}

pub(super) struct SessionIo {
    pub control: (SendStream, Sealer),
    pub bulk: (SendStream, mpsc::Receiver<Bytes>, Sealer),
    pub bulk_tx: mpsc::Sender<Bytes>,
    pub recv: HostReceiver,
    pub ui: Arc<dyn SessionUi>,
    pub mode: Mode,
    pub arrivals: Arc<std::sync::Mutex<Vec<Arrivals>>>,
    pub feedback: Arc<Feedback>,
    pub paths: Paths,
    pub direct: Direct,
    pub camera: (crate::camera::Feed, Sealer),
    pub mic: (u64, mpsc::Receiver<Bytes>, Sealer),
    pub files: (Files, OwnedTask<()>),
    pub remote: Arc<std::sync::Mutex<Option<RemoteOffer>>>,
    pub stats: Arc<std::sync::Mutex<Stats>>,
    pub term_in: (mpsc::Receiver<(u32, Bytes)>, Arc<AtomicUsize>),
}

pub(super) struct Direct {
    pub offers: mpsc::Sender<DirectOffer>,
    pub task: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
}

pub(super) enum Mode {
    Desktop {
        clip: Arc<std::sync::Mutex<Box<dyn ClipboardSync>>>,
        enabled: Arc<AtomicBool>,
    },
    Browser,
}

enum ClipApply {
    Text(String),
    Files(RemoteOffer),
}

struct FilesCloseGuard(Files);

impl Drop for FilesCloseGuard {
    fn drop(&mut self) {
        self.0.close();
    }
}

pub(super) async fn run(
    sid: u32,
    io: SessionIo,
    tx: super::queue::Sender,
    rx: super::queue::Receiver,
) {
    let SessionIo {
        control: (send, sealer),
        bulk: (bulk_send, bulk_rx, bulk_sealer),
        bulk_tx,
        mut recv,
        ui,
        mode,
        arrivals,
        feedback,
        paths,
        direct: Direct {
            offers,
            task: direct_task,
        },
        mic: (session_id, mut mic_rx, mut mic_sealer),
        camera: (camera, camera_sealer),
        files: (files, _files_task),
        remote,
        stats,
        term_in: (mut term_rx, term_bytes),
    } = io;
    let _files_guard = FilesCloseGuard(files.clone());
    let mut file_notices = files.notices();
    let notices_ui = ui.clone();
    let notices = async move {
        while let Some(n) = file_notices.recv().await {
            notices_ui
                .event(SessionEvent::FileError {
                    name: n.name,
                    error: n.error,
                })
                .map_err(|_| ui_closed())?;
        }
        std::future::pending::<Result<()>>().await
    };
    let files_in = files.clone();
    let files_out = files.clone();
    let camera_tx = camera.clone();
    let camera_writer = camera_tx.send(session_id, paths.clone(), camera_sealer);
    let mic_paths = paths.clone();
    let route_paths = paths.clone();
    let (media_tx, mut media_rx) = watch::channel(false);
    let mic_media_rx = media_tx.subscribe();
    info!(sid, "session started");
    let local_clip = match mode {
        Mode::Desktop { clip, enabled } => Some((clip, enabled)),
        Mode::Browser => None,
    };
    type ClipApplyState = (
        Arc<std::sync::Mutex<Box<dyn ClipboardSync>>>,
        Arc<AtomicBool>,
        Arc<std::sync::Mutex<Option<ClipApply>>>,
        Arc<tokio::sync::Notify>,
    );
    let apply_state: Option<ClipApplyState> = local_clip.as_ref().map(|(clip, enabled)| {
        (
            clip.clone(),
            enabled.clone(),
            Arc::new(std::sync::Mutex::new(None)),
            Arc::new(tokio::sync::Notify::new()),
        )
    });
    let apply_slot = match (&local_clip, &apply_state) {
        (Some((_, enabled)), Some((_, _, queue, notify))) => {
            Some((enabled.clone(), queue.clone(), notify.clone()))
        }
        _ => None,
    };
    let overflow = tx.clone();
    let disconnect_check = tx.clone();
    let term_tx = tx.clone();
    let term_writer = async move {
        while let Some((id, data)) = term_rx.recv().await {
            let _ = term_bytes.try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some(cur.saturating_sub(data.len()))
            });
            for chunk in data.chunks(MAX_INPUT) {
                if term_tx
                    .send_paced(ControllerMsg::Terminal(Some(TermRequest::Input {
                        id,
                        data: chunk.to_vec(),
                    })))
                    .await
                    .is_err()
                {
                    return std::future::pending::<()>().await;
                }
            }
        }
        std::future::pending::<()>().await
    };
    let writer = async move {
        write_lane(send, rx, sealer, Some(paths)).await?;
        anyhow::ensure!(!overflow.failed(), "controller command queue overflow");
        anyhow::Ok(())
    };
    let bulk_writer = async move {
        write_lane(bulk_send, bulk_rx, bulk_sealer, None).await?;
        std::future::pending::<()>().await;
        anyhow::Ok(())
    };

    let out = ui.clone();
    let st = stats.clone();
    let reporter_stats = stats.clone();
    let keyframe_tx = tx.clone();
    let pads_tx = tx.clone();
    let pads = async move {
        let mut tick = tokio::time::interval(super::queue::PAD_REFRESH);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let _ = pads_tx.refresh_pads();
        }
    };
    let acker = feedback.clone();
    let video_stats = recv.video_stats();
    let reporter_feedback = feedback.clone();
    let reader = async move {
        let mut path_announced = false;
        let mut cursor = super::cursor::CursorReceiver::default();
        let mut partial: std::collections::HashMap<u32, Vec<u8>> = Default::default();
        loop {
            let msg = match recv.recv().await? {
                FromHost::Video {
                    stream,
                    packet: p,
                    arrived,
                    direct,
                } => {
                    let h = VideoHeader::decode_any(&p)
                        .ok_or_else(|| anyhow::anyhow!("bad video packet header"))?;
                    anyhow::ensure!(
                        h.stream == stream,
                        "a video packet of stream {} came on stream {stream}",
                        h.stream
                    );
                    {
                        let mut s = st.lock().unwrap();
                        s.last_msg = Instant::now();
                        s.frames[stream as usize] += 1;
                        s.total += 1;
                        s.bytes += p.len();
                        if stream == 0 {
                            s.w = h.width;
                            s.h = h.height;
                        }
                    }
                    if !path_announced {
                        media_tx.send_if_modified(|cur| {
                            if *cur == direct {
                                return false;
                            }
                            *cur = direct;
                            true
                        });
                    }
                    match out.native_video(&h, p) {
                        Ok(()) => {
                            arrivals.lock().unwrap()[stream as usize].native_ack(h.seq);
                            acker.ack(stream, h.seq, arrived);
                        }
                        Err(p) => {
                            arrivals.lock().unwrap()[stream as usize].record(h.seq, arrived);
                            out.packet(p).map_err(|_| ui_closed())?;
                        }
                    }
                    continue;
                }
                FromHost::VideoEvent(stream, v) => {
                    match v {
                        Video::Skipped { seq, arrived } => {
                            let mut s = st.lock().unwrap();
                            s.last_msg = Instant::now();
                            s.skipped += 1;
                            s.total_skipped += 1;
                            drop(s);
                            acker.ack(stream, seq, arrived);
                        }
                        Video::Lost { decoded } => acker.lost(stream, decoded),
                        Video::Keyframe { after } => {
                            keyframe_tx.send(ControllerMsg::RequestKeyframe { after, stream })?;
                        }
                        Video::Frame(_) => unreachable!("delivered as FromHost::Video"),
                    }
                    continue;
                }
                FromHost::Audio(p) => {
                    {
                        let mut s = st.lock().unwrap();
                        s.last_msg = Instant::now();
                        s.bytes += p.len();
                    }
                    out.packet(p).map_err(|_| ui_closed())?;
                    continue;
                }
                FromHost::Pong(t) => {
                    let sample = now_us().saturating_sub(t) as f32 / 1000.0;
                    let rtt = {
                        let mut s = st.lock().unwrap();
                        s.last_msg = Instant::now();
                        if let Some(prev) = s.last_rtt_sample {
                            let diff = (sample - prev).abs();
                            s.jitter = Some(match s.jitter {
                                Some(j) => j * 0.75 + diff * 0.25,
                                None => diff,
                            });
                        }
                        s.last_rtt_sample = Some(sample);
                        s.min_rtt = Some(match s.min_rtt {
                            Some(m) => m.min(sample),
                            None => sample,
                        });
                        let rtt = match s.rtt {
                            Some(r) => r * 0.7 + sample * 0.3,
                            None => sample,
                        };
                        s.rtt = Some(rtt);
                        rtt
                    };
                    recv.set_rtt(rtt as f64);
                    continue;
                }
                FromHost::Control(m) => m,
            };
            st.lock().unwrap().last_msg = Instant::now();
            match msg {
                HostMsg::Hello(h) => {
                    let max_streams = h.max_streams();
                    let current = h.shown.first().copied().unwrap_or(0);
                    out.event(SessionEvent::Hello {
                        hostname: h.hostname,
                        os: h.os,
                        version: h.version,
                        displays: h.displays,
                        current,
                        shown: h.shown,
                        max_streams,
                        codecs: h.codecs.into_iter().filter(|c| c.is_known()).collect(),
                        platform: h.platform.or_linux(),
                        touch: h.touch,
                        actions: h.actions.into_iter().filter(|a| a.is_known()).collect(),
                    })
                    .map_err(|_| ui_closed())?;
                }
                HostMsg::Displays { displays, shown } => {
                    let current = shown.first().copied().unwrap_or(0);
                    out.event(SessionEvent::Displays {
                        displays,
                        current,
                        shown,
                    })
                    .map_err(|_| ui_closed())?;
                }
                HostMsg::Applications {
                    state,
                    windows,
                    first_seq,
                } => {
                    out.event(SessionEvent::Applications {
                        state: if state.is_known() {
                            state
                        } else {
                            ApplicationState::Failed
                        },
                        windows,
                        first_seq,
                    })
                    .map_err(|_| ui_closed())?;
                }
                HostMsg::Notice(Some(n)) => {
                    out.event(SessionEvent::Notice { notice: n.into() })
                        .map_err(|_| ui_closed())?;
                }
                HostMsg::Notice(None) => debug!(sid, "skipping a notice from a newer host"),
                HostMsg::Clipboard { text } => {
                    files_in.remote_cleared();
                    match &apply_slot {
                        Some((enabled, queue, notify)) => {
                            if enabled.load(Ordering::Relaxed) {
                                let prev = queue.lock().unwrap().replace(ClipApply::Text(text));
                                if let Some(ClipApply::Files(old)) = prev {
                                    old.ready();
                                }
                                notify.notify_one();
                            }
                        }
                        None => {
                            out.event(SessionEvent::Clipboard { text })
                                .map_err(|_| ui_closed())?;
                        }
                    }
                }
                HostMsg::Files(Some(m)) => {
                    if let Some(offer) = files_in.handle(m) {
                        *remote.lock().unwrap() = Some(offer.clone());
                        match &apply_slot {
                            Some((enabled, queue, notify)) => {
                                if enabled.load(Ordering::Relaxed) {
                                    if !offer.is_image() {
                                        out.event(SessionEvent::ClipboardFiles {
                                            clip: offer.clip(), items: offer.items().to_vec(),
                                        }).map_err(|_| ui_closed())?;
                                    }
                                    let prev =
                                        queue.lock().unwrap().replace(ClipApply::Files(offer));
                                    if let Some(ClipApply::Files(old)) = prev {
                                        old.ready();
                                    }
                                    notify.notify_one();
                                } else {
                                    offer.ready();
                                }
                            }
                            None => {
                                out.event(SessionEvent::ClipboardFiles {
                                    clip: offer.clip(),
                                    items: offer.items().to_vec(),
                                })
                                .map_err(|_| ui_closed())?;
                                offer.ready();
                            }
                        }
                    }
                }
                HostMsg::Files(None) => {}
                // 只有独立的设备操作会话才接收结果，普通会话不处理。
                HostMsg::DeviceAction(_) => {}
                HostMsg::Bye(reason) => {
                    if let ByeReason::Unknown(n) = reason {
                        info!(
                            sid,
                            reason = n,
                            "the host ended the session for a reason this version doesn't know"
                        );
                    }
                    return Err(Problem::from(reason).into());
                }
                HostMsg::Cursor { visibility, shape } => {
                    let state = cursor.update(visibility, shape);
                    out.packet(media::cursor_packet(&state))
                        .map_err(|_| ui_closed())?;
                }
                HostMsg::CursorImage { reference, image } => {
                    if let Some(state) = cursor.image(reference, image) {
                        out.packet(media::cursor_packet(&state))
                            .map_err(|_| ui_closed())?;
                    }
                }
                HostMsg::Encoder(e) => {
                    out.event(SessionEvent::Encoder {
                        stream: e.stream,
                        codec: e.codec,
                        name: e.name,
                        hardware: e.hardware,
                        width: e.width,
                        height: e.height,
                    })
                    .map_err(|_| ui_closed())?;
                }
                HostMsg::Direct(offer) => {
                    let _ = offers.try_send(offer);
                }
                HostMsg::MediaPath { direct } => {
                    debug!(sid, direct, "host selected the media path");
                    path_announced = true;
                    media_tx.send_if_modified(|cur| {
                        if *cur == direct {
                            return false;
                        }
                        *cur = direct;
                        true
                    });
                }
                HostMsg::Mic { state, detail } => {
                    let state = if state.is_known() {
                        state
                    } else {
                        MicState::Unsupported
                    };
                    out.event(SessionEvent::Mic { state, detail })
                        .map_err(|_| ui_closed())?;
                }
                HostMsg::Camera { generation, state } => {
                    if state.is_known() {
                        camera.status(generation, state);
                        let _ = out.event(SessionEvent::Camera { generation, state });
                    }
                }
                HostMsg::Annotation { generation } => {
                    out.event(SessionEvent::Annotation { generation }).map_err(|_| ui_closed())?;
                }
                HostMsg::HostMute { on, failed } => {
                    out.event(SessionEvent::HostMute { on, failed })
                        .map_err(|_| ui_closed())?;
                }
                HostMsg::Privacy { state, detail } => {
                    let state = if state.is_known() {
                        state
                    } else {
                        PrivacyState::Unavailable
                    };
                    out.event(SessionEvent::Privacy { state, detail })
                        .map_err(|_| ui_closed())?;
                }
                HostMsg::VirtualDisplay {
                    state,
                    display,
                    width,
                    height,
                    detail,
                } => {
                    let state = if state.is_known() {
                        state
                    } else {
                        airhand_proto::session::VirtualDisplayState::Unavailable
                    };
                    out.event(SessionEvent::VirtualDisplay {
                        state,
                        display,
                        width,
                        height,
                        detail,
                    })
                    .map_err(|_| ui_closed())?;
                }
                HostMsg::Unlock { state, detail } => {
                    let state = if state.is_known() {
                        state
                    } else {
                        airhand_proto::session::UnlockState::Unsupported
                    };
                    out.event(SessionEvent::Unlock { state, detail })
                        .map_err(|_| ui_closed())?;
                }
                HostMsg::Gamepad { state, detail } => {
                    let state = if state.is_known() {
                        state
                    } else {
                        GamepadSupport::Unsupported
                    };
                    out.event(SessionEvent::Gamepad { state, detail })
                        .map_err(|_| ui_closed())?;
                }
                HostMsg::Rumble { pad, large, small } if pad < MAX_GAMEPADS => {
                    out.event(SessionEvent::Rumble { pad, large, small })
                        .map_err(|_| ui_closed())?;
                }
                HostMsg::Rumble { pad, .. } => {
                    debug!(sid, pad, "ignoring rumble for an unknown pad")
                }
                HostMsg::Terminal(Some(e)) => {
                    let event = match e {
                        TermEvent::Opened {
                            id,
                            token,
                            offset,
                            resumed,
                        } => {
                            partial.remove(&id);
                            SessionEvent::TerminalOpened {
                                term: id,
                                token: crate::secure::hex(&token),
                                offset,
                                resumed,
                            }
                        }
                        TermEvent::Output { id, data } => {
                            let (data, bytes) = if let Some(mut buf) = partial.remove(&id) {
                                let res = utf8_chunk(&mut buf, &data);
                                if !buf.is_empty() {
                                    partial.insert(id, buf);
                                }
                                res
                            } else {
                                let mut buf = Vec::new();
                                let res = utf8_chunk(&mut buf, &data);
                                if !buf.is_empty() && partial.len() < MAX_PARTIAL_TERMS {
                                    partial.insert(id, buf);
                                }
                                res
                            };
                            if bytes == 0 {
                                continue;
                            }
                            SessionEvent::TerminalOutput {
                                term: id,
                                data,
                                bytes,
                            }
                        }
                        TermEvent::Exited { id, code } => {
                            if let Some(rest) = partial.remove(&id).filter(|p| !p.is_empty()) {
                                out.event(SessionEvent::TerminalOutput {
                                    term: id,
                                    data: String::from_utf8_lossy(&rest).into_owned(),
                                    bytes: rest.len() as u32,
                                })
                                .map_err(|_| ui_closed())?;
                            }
                            SessionEvent::TerminalExited { term: id, code }
                        }
                        TermEvent::Failed { id, error, detail } => {
                            partial.remove(&id);
                            SessionEvent::TerminalFailed {
                                term: id,
                                error: if error.is_known() {
                                    error
                                } else {
                                    TermError::Unavailable
                                },
                                detail,
                            }
                        }
                    };
                    out.event(event).map_err(|_| ui_closed())?;
                }
                HostMsg::Terminal(None) => {}
            }
        }
        #[allow(unreachable_code)]
        anyhow::Ok(())
    };

    let out = ui.clone();
    let pinger = feedback.clone();
    let ticker = async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last = None;
        loop {
            let periodic = tokio::select! {
                _ = tick.tick() => true,
                Ok(()) = media_rx.changed() => false,
            };
            let direct = *media_rx.borrow_and_update();
            let event = {
                let mut s = stats.lock().unwrap();
                if s.last_msg.elapsed() > HOST_TIMEOUT {
                    return Err(Problem::HostUnresponsive.into());
                }
                if periodic {
                    let now = Instant::now();
                    if let Some(prev) = last.replace(now) {
                        s.finish_interval(now.duration_since(prev));
                    }
                }
                s.event(direct, RouteStats::read(&route_paths, direct))
            };
            out.event(event).map_err(|_| ui_closed())?;
            if periodic {
                pinger.ping();
            }
        }
        #[allow(unreachable_code)]
        anyhow::Ok(())
    };
    let reporter = async move {
        let mut tick = tokio::time::interval(REPORT_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            for (stream, stats) in video_stats.iter().enumerate() {
                let r = stats.take();
                if !r.is_empty() {
                    {
                        let mut s = reporter_stats.lock().unwrap();
                        s.reported += r.frames;
                        s.stalled += r.stalled;
                    }
                    reporter_feedback.report(stream as u8, r);
                }
            }
        }
    };
    let repeater = async move { feedback.run_repeats().await };

    let clip_applier = async move {
        let Some((clip, enabled, queue, notify)) = apply_state else {
            return std::future::pending::<()>().await;
        };
        loop {
            let notified = notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let job = queue.lock().unwrap().take();
            if let Some(job) = job {
                if !enabled.load(Ordering::Relaxed) {
                    if let ClipApply::Files(offer) = job {
                        offer.ready();
                    }
                    continue;
                }
                let clip = clip.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let c = clip.lock().unwrap();
                    match job {
                        ClipApply::Text(text) => c.apply(text),
                        ClipApply::Files(offer) => c.apply_files(offer),
                    }
                })
                .await;
                continue;
            }
            notified.await;
        }
    };

    let clipper = async move {
        let Some((clip, enabled)) = local_clip else {
            return std::future::pending().await;
        };
        let mut tick = tokio::time::interval(CLIPBOARD_POLL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let clip_for_changes = clip.clone();
        let mut clip_changes = tokio::task::spawn_blocking(move || {
            clip_for_changes.lock().unwrap().changes()
        })
        .await
        .unwrap_or(None);
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                ok = clip_changed(&mut clip_changes) => {
                    if !ok {
                        clip_changes = None;
                        continue;
                    }
                }
            }
            let clip_for_poll = clip.clone();
            let got = tokio::task::spawn_blocking(move || clip_for_poll.lock().unwrap().poll())
                .await
                .unwrap_or(None);
            let Some(got) = got else { continue };
            if !enabled.load(Ordering::Relaxed) {
                continue;
            }
            match got {
                Clip::Text(text) => {
                    files_out.withdraw();
                    send_clipboard(&bulk_tx, text);
                }
                Clip::Image { png, .. } => {
                    files_out.offer_image(png);
                }
                Clip::Files(paths) => {
                    let local = tokio::task::spawn_blocking(move || LocalFs::new(&paths)).await;
                    if let Ok(local) = local
                        && !local.is_empty()
                    {
                        files_out.offer(Arc::new(local));
                    }
                }
            }
        }
    };

    let direct = async move {
        direct_task.await;
        std::future::pending::<()>().await
    };
    let mic = async move {
        let mut bundler = Bundler::default();
        while let Some(packet) = mic_rx.recv().await {
            let Some(plain) = bundler.bundle_packet(packet) else {
                continue;
            };
            let d = match mic_sealer.seal_datagram(session_id, datagram::AUDIO, &plain) {
                Ok(d) => Bytes::from(d),
                Err(e) => {
                    debug!(sid, "can't seal a microphone packet: {e:#}");
                    continue;
                }
            };
            let direct = (*mic_media_rx.borrow())
                .then(|| mic_paths.direct())
                .flatten();
            if let Some(conn) = direct {
                match conn.send_datagram(d.clone()) {
                    Ok(()) => {}
                    Err(e) => {
                        debug!(sid, "direct mic datagram failed, falling back to relay: {e}");
                        if matches!(e, quinn::SendDatagramError::ConnectionLost(_)) {
                            mic_paths.report_broken(&conn);
                        }
                        if let Err(e) = mic_paths.relay().send_datagram(d) {
                            debug!(sid, "dropped a microphone packet: {e}");
                        }
                    }
                }
            } else if let Err(e) = mic_paths.relay().send_datagram(d) {
                debug!(sid, "dropped a microphone packet: {e}");
            }
        }
        std::future::pending::<()>().await
    };
    let result: Result<()> = tokio::select! {
        r = reader => r,
        r = ticker => r,
        _ = repeater => Ok(()),
        () = reporter => Ok(()),
        () = clipper => Ok(()),
        () = clip_applier => Ok(()),
        () = term_writer => Ok(()),
        () = direct => Ok(()),
        () = camera_writer => Ok(()),
        () = mic => Ok(()),
        r = notices => r,
        () = pads => Ok(()),
        r = writer => r.and(Err(Problem::SessionEnded.into())),
        r = bulk_writer => r.and(Err(Problem::SessionEnded.into())),
    };
    files.close();
    if disconnect_check.disconnected() {
        return;
    }
    let reason = match result {
        Ok(()) => Problem::SessionEnded,
        Err(e) => Problem::from_error(e, Problem::failed),
    };
    let retry = !reason.is_final();
    info!(sid, retry, "session ended: {reason}");
    if ui.event(SessionEvent::Closed { reason, retry }).is_err() {
        warn!(sid, "couldn't tell the console that the session ended");
    }
}

fn utf8_chunk(pending: &mut Vec<u8>, data: &[u8]) -> (String, u32) {
    pending.extend_from_slice(data);
    let mut out = String::with_capacity(pending.len());
    let mut rest: &[u8] = pending;
    loop {
        match std::str::from_utf8(rest) {
            Ok(s) => {
                out.push_str(s);
                rest = &[];
                break;
            }
            Err(e) => {
                let (valid, after) = rest.split_at(e.valid_up_to());
                out.push_str(std::str::from_utf8(valid).expect("checked"));
                match e.error_len() {
                    Some(n) => {
                        out.push(char::REPLACEMENT_CHARACTER);
                        rest = &after[n..];
                    }
                    None => {
                        rest = after;
                        break;
                    }
                }
            }
        }
    }
    let used = (pending.len() - rest.len()) as u32;
    let keep = rest.len();
    pending.drain(..pending.len() - keep);
    (out, used)
}

fn ui_closed() -> anyhow::Error {
    anyhow::anyhow!("the console was closed")
}

async fn clip_changed(rx: &mut Option<watch::Receiver<u64>>) -> bool {
    match rx {
        Some(rx) => rx.changed().await.is_ok(),
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_updates_do_not_consume_the_rate_interval() {
        let mut stats = Stats::default();
        stats.frames[0] = 30;
        stats.bytes = 1000;
        stats.finish_interval(Duration::from_secs(1));
        stats.frames[1] = 60;
        stats.bytes = 2000;
        for direct in [true, false] {
            let SessionEvent::Stats {
                fps,
                kbps,
                direct: path,
                ..
            } = stats.event(direct, None)
            else {
                unreachable!()
            };
            assert_eq!((fps, kbps, path), (30.0, 8.0, direct));
        }
        stats.finish_interval(Duration::from_secs(1));
        assert_eq!((stats.last_fps, stats.last_kbps), (60.0, 16.0));
    }

    #[tokio::test]
    async fn clip_changed_wakes_on_update_and_handles_closed_sender() {
        let (tx, rx) = watch::channel(0u64);
        let mut opt = Some(rx);
        tx.send_modify(|n| *n += 1);
        assert!(
            tokio::time::timeout(Duration::from_millis(200), clip_changed(&mut opt))
                .await
                .unwrap()
        );
        drop(tx);
        assert!(
            !tokio::time::timeout(Duration::from_millis(200), clip_changed(&mut opt))
                .await
                .unwrap()
        );
    }

    #[test]
    fn terminal_output_is_decoded_across_chunks() {
        let text = "a你好🙂z".as_bytes();
        for cut in 0..=text.len() {
            let mut pending = Vec::new();
            let (a, n) = utf8_chunk(&mut pending, &text[..cut]);
            let (b, m) = utf8_chunk(&mut pending, &text[cut..]);
            assert_eq!(format!("{a}{b}"), "a你好🙂z", "cut at {cut}");
            assert_eq!(n + m, text.len() as u32);
            assert!(pending.is_empty());
        }
        let mut pending = Vec::new();
        assert_eq!(
            utf8_chunk(&mut pending, b"x\xffy"),
            ("x\u{fffd}y".into(), 3)
        );
        assert_eq!(
            utf8_chunk(&mut pending, &"好".as_bytes()[..2]),
            (String::new(), 0)
        );
        assert_eq!(pending.len(), 2);
    }

    fn ack(seq: u32) -> Option<ControllerDatagram> {
        Some(ControllerDatagram::Ack {
            seq,
            arrived: 0,
            stream: 0,
        })
    }

    #[test]
    fn stall_share_is_smoothed_and_bounded() {
        let p = stall_share(0.0, 60, 6);
        assert!((p - 5.0).abs() < 1e-4, "{p}");
        let mut q = p;
        for _ in 0..10 {
            q = stall_share(q, 60, 6);
        }
        assert!((q - 10.0).abs() < 0.01, "{q}");
        assert!((stall_share(100.0, 0, 4) - 100.0).abs() < 1e-4);
        assert!((stall_share(10.0, 0, 0) - 5.0).abs() < 1e-4);
        assert_eq!(stall_share(0.08, 0, 0), 0.0);
        assert_eq!(stall_share(0.0, 60, 0), 0.0);
    }

    #[test]
    fn acks_are_repeated_only_when_no_new_ones_follow() {
        let mut a = AckState::default();
        let t0 = Instant::now();
        assert_eq!(a.repeat(t0), None);
        assert!(!a.repeating());
        let frame = Duration::from_micros(16_667);
        for i in 1..=10u32 {
            let now = t0 + frame * i;
            assert_eq!(a.ack(i, 0, now), ack(i));
            assert_eq!(a.repeat(now + frame / 2), None, "frame {i}");
        }
        let last = t0 + frame * 10;
        assert_eq!(a.ack(7, 0, last), None);
        assert_eq!(a.ack(10, 0, last), None);
        assert_eq!(a.last(), ack(10));
        let mut now = last;
        let mut repeats = 0;
        for _ in 0..20 {
            now += Duration::from_millis(10);
            if a.repeat(now).is_some() {
                repeats += 1;
            }
        }
        assert_eq!(repeats, ACK_REPEATS);
        assert_eq!(a.last(), ack(10));
        assert!(!a.repeating());
        assert_eq!(a.ack(11, 0, now), ack(11));
        assert!(a.repeating());
        let mut a = AckState::default();
        assert_eq!(a.ack(u32::MAX, 0, t0), ack(u32::MAX));
        assert_eq!(a.ack(0, 0, t0), ack(0));
    }

    #[tokio::test]
    async fn repeats_resume_after_going_idle() {
        let (client, server) = crate::tests::quic_pair().await;
        let (sealer, _opener) = crate::secure::test_lane(false);
        let feedback = Arc::new(Feedback::new(DatagramSender::new(
            1,
            Paths::new(client),
            sealer,
        )));
        let _repeater = {
            let f = feedback.clone();
            OwnedTask(tokio::spawn(async move { f.run_repeats().await }))
        };
        for seq in 1..=2u32 {
            feedback.ack(0, seq, 0);
            let until = tokio::time::Instant::now() + Duration::from_millis(400);
            let mut sent = 0;
            while let Ok(Ok(_)) = tokio::time::timeout_at(until, server.read_datagram()).await {
                sent += 1;
            }
            assert_eq!(sent, 1 + ACK_REPEATS as usize, "frame {seq}");
            assert!(!feedback.acks.lock().unwrap()[0].repeating());
        }
    }

    #[test]
    fn event_json_shape() {
        use serde_json::json;
        let n = SessionEvent::Notice {
            notice: Notice::CaptureFailed {
                detail: "0x887A0026".into(),
            }
            .into(),
        };
        assert_eq!(
            serde_json::to_value(&n).unwrap(),
            json!({ "type": "notice", "notice": { "kind": "captureFailed", "detail": "0x887A0026" } })
        );
        let n = SessionEvent::Notice {
            notice: Notice::Wayland.into(),
        };
        assert_eq!(
            serde_json::to_value(&n).unwrap(),
            json!({ "type": "notice", "notice": { "kind": "wayland" } })
        );
        let n = SessionEvent::Notice {
            notice: Notice::MissingPermissions {
                screen: false,
                input: true,
            }
            .into(),
        };
        assert_eq!(
            serde_json::to_value(&n).unwrap(),
            json!({ "type": "notice", "notice": { "kind": "missingPermissions", "screen": false, "input": true } })
        );
        let n = SessionEvent::Notice {
            notice: Notice::AudioRecovered.into(),
        };
        assert_eq!(
            serde_json::to_value(&n).unwrap(),
            json!({ "type": "notice", "notice": { "kind": "audioRecovered" } })
        );
        let n = SessionEvent::Notice {
            notice: Notice::Awdl { active: true }.into(),
        };
        assert_eq!(
            serde_json::to_value(&n).unwrap(),
            json!({ "type": "notice", "notice": { "kind": "awdl", "active": true } })
        );
        let n = SessionEvent::Notice {
            notice: Notice::WindowsToGo.into(),
        };
        assert_eq!(
            serde_json::to_value(&n).unwrap(),
            json!({ "type": "notice", "notice": { "kind": "windowsToGo" } })
        );
        let c = SessionEvent::Closed {
            reason: Problem::from(airhand_proto::session::ByeReason::Kicked),
            retry: false,
        };
        assert_eq!(
            serde_json::to_value(&c).unwrap(),
            json!({ "type": "closed", "reason": { "kind": "kicked" }, "retry": false })
        );
        assert_eq!(
            serde_json::to_value(SessionEvent::TerminalOutput {
                term: 2,
                data: "ok".into(),
                bytes: 2
            })
            .unwrap(),
            json!({ "type": "terminalOutput", "term": 2, "data": "ok", "bytes": 2 })
        );
        assert_eq!(
            serde_json::to_value(SessionEvent::TerminalFailed {
                term: 2,
                error: TermError::NoUser,
                detail: None
            })
            .unwrap(),
            json!({ "type": "terminalFailed", "term": 2, "error": "noUser", "detail": null })
        );
        let c = SessionEvent::Clipboard { text: "hi".into() };
        assert_eq!(
            serde_json::to_value(&c).unwrap(),
            json!({ "type": "clipboard", "text": "hi" })
        );
        assert_eq!(
            serde_json::to_value(SessionEvent::Mic {
                state: MicState::NoDriver,
                detail: None
            })
            .unwrap(),
            json!({ "type": "mic", "state": "noDriver", "detail": null })
        );
        assert_eq!(
            serde_json::to_value(SessionEvent::Mic {
                state: MicState::Failed,
                detail: Some("0x8889000A".into())
            })
            .unwrap(),
            json!({ "type": "mic", "state": "failed", "detail": "0x8889000A" })
        );
        let h = SessionEvent::Hello {
            hostname: "Pixel".into(),
            os: "Android 15".into(),
            version: "0.1.0".into(),
            displays: vec![],
            current: 0,
            shown: vec![0],
            max_streams: 1,
            codecs: vec![Codec::H265],
            platform: Platform::Android,
            touch: true,
            actions: vec![SystemAction::Back, SystemAction::QuickSettings],
        };
        let v = serde_json::to_value(&h).unwrap();
        assert_eq!(v["platform"], json!("android"));
        assert_eq!(v["touch"], json!(true));
        assert_eq!(v["actions"], json!(["back", "quickSettings"]));
        assert_eq!(v["codecs"], json!(["h265"]));
        assert_eq!((&v["shown"], &v["maxStreams"]), (&json!([0]), &json!(1)));
        let d = SessionEvent::Displays {
            displays: vec![],
            current: 1,
            shown: vec![1, 0],
        };
        assert_eq!(
            serde_json::to_value(&d).unwrap(),
            json!({ "type": "displays", "displays": [], "current": 1, "shown": [1, 0] })
        );
        let e = SessionEvent::Encoder {
            stream: 1,
            codec: Codec::AV1,
            name: "NVENC".into(),
            hardware: true,
            width: 1920,
            height: 1080,
        };
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            json!({ "type": "encoder", "stream": 1, "codec": "av1", "name": "NVENC", "hardware": true, "width": 1920, "height": 1080 })
        );
        let s = SessionEvent::Stats {
            fps: 30.0,
            kbps: 1.0,
            rtt_ms: None,
            jitter_ms: Some(1.5),
            stall_pct: 0.0,
            width: 1,
            height: 1,
            frames: 2,
            route: None,
            direct: true,
        };
        let sv = serde_json::to_value(&s).unwrap();
        assert_eq!(sv["rttMs"], json!(null));
        assert_eq!(sv["jitterMs"], json!(1.5));
        assert_eq!(sv["stallPct"], json!(0.0));
        assert_eq!(sv["direct"], json!(true));
        let c = SessionEvent::Closed {
            reason: Problem::from(airhand_proto::session::ByeReason::CodeChanged),
            retry: false,
        };
        assert_eq!(
            serde_json::to_value(&c).unwrap(),
            json!({ "type": "closed", "reason": { "kind": "codeChanged" }, "retry": false })
        );
        assert_eq!(
            serde_json::to_value(SessionEvent::Unlock {
                state: airhand_proto::session::UnlockState::Unlocked,
                detail: None,
            })
            .unwrap(),
            json!({ "type": "unlock", "state": "unlocked" })
        );
        assert_eq!(
            serde_json::to_value(SessionEvent::Unlock {
                state: airhand_proto::session::UnlockState::Blocked,
                detail: Some("UAC prompt active".into()),
            })
            .unwrap(),
            json!({ "type": "unlock", "state": "blocked", "detail": "UAC prompt active" })
        );
        assert_eq!(
            serde_json::to_value(SessionEvent::HostMute {
                on: true,
                failed: false,
            })
            .unwrap(),
            json!({ "type": "hostMute", "on": true, "failed": false })
        );
    }
}
