use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use bytes::Bytes;
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::runtime::Handle;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::task::JoinSet;
use tracing::{debug, warn};

use crate::controller::{
    ClipboardSync, Command, ConnectOptions, ControllerService, Frontend, HostOnline, SessionEvent,
    SessionUi, UiClosed,
};
use crate::files::{Provider, RemoteFile};
use crate::net::Report;
use crate::secure::Identity;
use crate::{LinkConfig, Problem, ServerState};
use airhand_proto::files::{FileEntry, FileError, FileKind};
use airhand_proto::media::{Kind, VideoHeader};
use airhand_proto::session::Codec;
use std::collections::{HashMap, HashSet};

pub const MAX_MESSAGE: usize = 4 << 20;
const OUTBOX: usize = 1024;
const OUTBOX_BYTES: usize = 32 << 20;
const RAW_VIDEO_MAX_QUEUED_BYTES: usize = 24 << 20;
const PING_EVERY: Duration = Duration::from_secs(15);
const IDLE_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_CONNECTING: usize = 64;
const MAX_FILE_TASKS: usize = 32;
const MAX_REMOTE_FILES: usize = 64;
const MAX_LOCAL_PENDING: usize = 128;
const MAX_KNOWN_FILES: usize = airhand_proto::files::MAX_TREE;

const BINARY_ACK: u8 = 1;
/// `4 | sid u32 LE | generation u32 LE | baseline JPEG`
const BINARY_CAMERA: u8 = 4;
fn parse_camera(b: &Bytes) -> Option<(u32, u32, Bytes)> {
    if b.first() != Some(&BINARY_CAMERA)
        || !(10..=9 + airhand_proto::session::MAX_CAMERA_JPEG).contains(&b.len())
    {
        return None;
    }
    let sid = u32::from_le_bytes(b[1..5].try_into().ok()?);
    let generation = u32::from_le_bytes(b[5..9].try_into().ok()?);
    Some((sid, generation, b.slice(9..)))
}

const BINARY_MIC: u8 = 2;
const BINARY_FILE: u8 = 3;
pub const FILE_CHANNEL: u32 = u32::MAX;
const NO_ERROR: u32 = u32::MAX;
const FILE_CHUNK: u32 = 1 << 20;
const FILE_WAIT: Duration = Duration::from_secs(60);

pub const RAW_VIDEO: u8 = 4;
pub const RAW_PIX_NV12: u8 = 1;
pub const RAW_HEADER_LEN: usize = 32;

#[derive(Debug, Clone)]
pub struct DecodedFrame {
    pub coded_width: u32,
    pub coded_height: u32,
    pub display_width: u32,
    pub display_height: u32,
    pub nv12: Vec<u8>,
}

pub trait NativeVideoDecoder: Send {
    fn decode(&mut self, data: &[u8], keyframe: bool) -> Result<Vec<DecodedFrame>>;
    fn reset(&mut self);
}

pub type DecoderFactory = fn(Codec) -> Result<Box<dyn NativeVideoDecoder>>;

/// Builds a loopback WebSocket binary packet with `[ch(4B LE) | RAW_VIDEO(32B) | NV12]`.
pub fn encode_raw_video_packet(
    ch: u32,
    stream: u8,
    keyframe: bool,
    seq: u32,
    ts_us: u64,
    frame: &DecodedFrame,
) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(4 + RAW_HEADER_LEN + frame.nv12.len());
    pkt.extend_from_slice(&ch.to_le_bytes());
    pkt.push(RAW_VIDEO);
    pkt.push(stream);
    pkt.push(RAW_PIX_NV12);
    pkt.push(u8::from(keyframe));
    pkt.extend_from_slice(&seq.to_le_bytes());
    pkt.extend_from_slice(&ts_us.to_le_bytes());
    pkt.extend_from_slice(&frame.coded_width.to_le_bytes());
    pkt.extend_from_slice(&frame.coded_height.to_le_bytes());
    pkt.extend_from_slice(&frame.display_width.to_le_bytes());
    pkt.extend_from_slice(&frame.display_height.to_le_bytes());
    pkt.extend_from_slice(&frame.nv12);
    pkt
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsMessage {
    Text(String),
    Binary(Bytes),
    Ping,
    Close,
}

pub struct Setup {
    pub link: Arc<LinkConfig>,
    pub identity: Identity,
    pub info: Value,
    pub report: Option<Report>,
    pub clipboard: Option<fn() -> Box<dyn ClipboardSync>>,
    pub session: Option<fn() -> SessionGuard>,
    pub video: Option<Arc<dyn NativeVideo>>,
    pub riv_decoder: Option<fn() -> DecodeFrame>,
    pub video_decoder: Option<DecoderFactory>,
    pub auth: Option<tokio::sync::watch::Receiver<Option<String>>>,
    pub meta: Option<crate::controller::ServerMetaHandler>,
}

/// 主窗口中第 0 路画面的位置，相对 WebView 左上角，按视口宽、高归一化。
#[derive(Clone, Copy, Debug, Deserialize)]
#[repr(C)]
pub struct VideoRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum VideoStatus {
    Prepared,
    Ready { width: u16, height: u16 },
    Stats { decode_ms: f32, presented_fps: f32 },
    Failed,
}

pub type VideoNotify = Arc<dyn Fn(VideoStatus) + Send + Sync>;

/// 仅控制台本地协议，不传给被控端。一个窗口同一时间只有一个前台会话。
pub trait NativeVideo: Send + Sync {
    fn layout(&self, ch: u32, generation: u32, rect: VideoRect, notify: VideoNotify);
    fn close(&self, ch: u32);
    fn submit(&self, ch: u32, header: &VideoHeader, packet: Vec<u8>) -> Result<(), Vec<u8>>;
}

pub type SessionGuard = Box<dyn Send + Sync>;

pub fn parse_ack(b: &[u8]) -> Option<(u32, u8, u32)> {
    let (head, stream) = match b.len() {
        10 => (&b[..9], b[9]),
        _ => (b, 0),
    };
    let [BINARY_ACK, s0, s1, s2, s3, q0, q1, q2, q3] = *head else {
        return None;
    };
    Some((
        u32::from_le_bytes([s0, s1, s2, s3]),
        stream,
        u32::from_le_bytes([q0, q1, q2, q3]),
    ))
}

pub fn parse_mic(b: &Bytes) -> Option<(u32, Bytes)> {
    let [BINARY_MIC, s0, s1, s2, s3, ..] = **b else {
        return None;
    };
    Some((u32::from_le_bytes([s0, s1, s2, s3]), b.slice(5..)))
}

pub fn parse_file(b: &Bytes) -> Option<(u32, Result<Bytes, FileError>)> {
    let [BINARY_FILE, r0, r1, r2, r3, e0, e1, e2, e3, ..] = **b else {
        return None;
    };
    let req = u32::from_le_bytes([r0, r1, r2, r3]);
    Some((
        req,
        match u32::from_le_bytes([e0, e1, e2, e3]) {
            NO_ERROR => Ok(b.slice(9..)),
            code => Err(FileError::from_code(code)),
        },
    ))
}

fn file_message(req: u32, r: Result<&[u8], FileError>) -> Bytes {
    let (err, data) = match r {
        Ok(d) => (NO_ERROR, d),
        Err(e) => (e.code(), &[][..]),
    };
    let mut b = Vec::with_capacity(12 + data.len());
    b.extend_from_slice(&FILE_CHANNEL.to_le_bytes());
    b.extend_from_slice(&req.to_le_bytes());
    b.extend_from_slice(&err.to_le_bytes());
    b.extend_from_slice(data);
    Bytes::from(b)
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Call {
    AppInfo,
    VideoLayout {
        ch: u32,
        generation: u32,
        rect: Option<VideoRect>,
    },
    Connect {
        code: String,
        ch: u32,
        #[serde(default)]
        clipboard: bool,
        #[serde(default)]
        file_panel: bool,
        #[serde(flatten)]
        opts: ConnectOptions,
    },
    Ping,
    ForwardClipboard { source: u32, sid: u32, clip: u32 },
    PrepareForward { sid: u32, source: u32, clip: u32, entry: FileEntry },
    PreparePicked { sid: u32, entry: FileEntry },
    Disk { sid: u32, remote: bool, action: airhand_proto::files::DiskOp },
    OfferFiles {
        sid: u32,
        items: Vec<FileEntry>,
    },
    FileListed {
        req: u32,
        #[serde(default)]
        entries: Vec<FileEntry>,
        #[serde(default)]
        error: Option<FileError>,
    },
    RemoteList {
        sid: u32,
        clip: u32,
        path: Vec<String>,
        #[serde(default)]
        recursive: bool,
    },
    RemoteRead {
        sid: u32,
        clip: u32,
        file: u32,
        req: u32,
        path: Vec<String>,
        size: u64,
        #[serde(default)]
        mtime: Option<u64>,
        offset: u64,
        len: u32,
    },
    RemoteClose {
        sid: u32,
        file: u32,
    },
    NativeDecode {
        sid: u32,
        codecs: Vec<Codec>,
    },
    #[serde(untagged)]
    Session(Command),
}

#[derive(Debug, Deserialize)]
struct Request {
    #[serde(default)]
    id: Option<u32>,
    #[serde(flatten)]
    call: Call,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerAccount<'a> {
    pub user_id: &'a str,
    pub username: &'a str,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Out<'a> {
    NativeVideo {
        ch: u32,
        generation: u32,
        status: VideoStatus,
    },
    Reply {
        id: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        ok: Option<Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        err: Option<Problem>,
    },
    Server {
        state: &'a ServerState,
    },
    Event {
        ch: u32,
        event: &'a SessionEvent,
    },
    HostOnline {
        code: u32,
    },
    DeviceStatus {
        #[serde(rename = "deviceId")]
        device_id: &'a str,
        code: u32,
        online: bool,
        name: &'a str,
        os: &'a str,
    },
    ServerMeta {
        #[serde(rename = "apiUrl")]
        api_url: Option<&'a str>,
        account: Option<ServerAccount<'a>>,
    },
    FileList {
        req: u32,
        path: Vec<String>,
    },
    FileRead {
        req: u32,
        path: Vec<String>,
        offset: u64,
        len: u32,
    },
}

pub async fn serve<S, E>(socket: S, setup: Setup) -> Result<()>
where
    S: Stream<Item = Result<WsMessage, E>> + Sink<WsMessage, Error = E> + Send,
    E: std::fmt::Display,
{
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::channel::<Queued>(OUTBOX);
    let overflow = Arc::new(Notify::new());
    let out = Outbox {
        tx,
        overflow: overflow.clone(),
        budget: Arc::new(Semaphore::new(OUTBOX_BYTES)),
        budget_total: OUTBOX_BYTES,
    };

    let writer = async move {
        let mut ping = tokio::time::interval(PING_EVERY);
        ping.tick().await;
        loop {
            let (msg, _permit) = tokio::select! {
                m = rx.recv() => match m {
                    Some(m) => match m.prepare().await {
                        Ok((msg, permit)) => (msg, Some(permit)),
                        Err(_) => return,
                    },
                    None => return,
                },
                _ = ping.tick() => (WsMessage::Ping, None),
            };
            if let Err(e) = sink.send(msg).await {
                debug!("sending to the console failed: {e}");
                return;
            }
        }
    };

    let _ = out.json(&Out::Server {
        state: &ServerState::Connecting,
    });
    let report: Report = {
        let out = out.clone();
        let host = setup.report;
        let last = Mutex::new(ServerState::Connecting);
        Arc::new(move |s: ServerState| {
            if let Some(r) = &host {
                r(s.clone());
            }
            let mut last = last.lock().unwrap();
            if *last != s {
                let _ = out.json(&Out::Server { state: &s });
                *last = s;
            }
        })
    };
    let host_online: HostOnline = {
        let out = out.clone();
        Arc::new(move |code| {
            let _ = out.json(&Out::HostOnline { code });
        })
    };
    let mut auth_rx = setup.auth;
    let initial_auth = auth_rx
        .as_mut()
        .and_then(|rx| rx.borrow_and_update().clone());
    let link = match initial_auth {
        Some(token) => {
            let mut next = (*setup.link).clone();
            next.auth_token = Some(token);
            Arc::new(next)
        }
        None => setup.link,
    };
    let mut console = Console {
        svc: Arc::new(ControllerService::start(
            link,
            Handle::current(),
            report,
            host_online,
            setup.identity,
        )),
        local: Arc::new(LocalLink {
            out: out.clone(),
            next: std::sync::atomic::AtomicU32::new(1),
            pending: Mutex::default(),
            closed: AtomicBool::new(false),
        }),
        remote: Arc::default(),
        out,
        info: setup.info,
        clipboard: setup.clipboard,
        session: setup.session,
        video: setup.video,
        riv_decoder: setup.riv_decoder,
        video_decoder: setup.video_decoder,
        native_sessions: Arc::default(),
        connect_tasks: JoinSet::new(),
        file_tasks: JoinSet::new(),
    };
    console.svc.set_device_status_handler({
        let out = console.out.clone();
        Arc::new(move |status| {
            let _ = out.json(&Out::DeviceStatus {
                device_id: &status.device_id,
                code: status.code,
                online: status.online,
                name: &status.name,
                os: &status.os,
            });
        })
    });
    console.svc.set_meta_handler({
        let out = console.out.clone();
        let meta = setup.meta;
        Arc::new(move |api_url, account| {
            if let Some(cb) = &meta {
                cb(api_url.clone(), account.clone());
            }
            let _ = out.json(&Out::ServerMeta {
                api_url: api_url.as_deref(),
                account: account.as_ref().map(|a| ServerAccount {
                    user_id: &a.user_id,
                    username: &a.username,
                }),
            });
        })
    });
    let svc_for_auth = Arc::clone(&console.svc);
    let watch_auth = async move {
        if let Some(ref mut rx) = auth_rx {
            while rx.changed().await.is_ok() {
                let token = rx.borrow_and_update().clone();
                svc_for_auth.set_auth_token(token);
            }
        }
        std::future::pending::<()>().await
    };

    let reader = async {
        let idle = tokio::time::sleep(IDLE_TIMEOUT);
        tokio::pin!(idle);
        loop {
            tokio::select! {
                _ = &mut idle => bail!("the console stopped responding"),
                Some(_) = console.connect_tasks.join_next(), if !console.connect_tasks.is_empty() => {}
                Some(_) = console.file_tasks.join_next(), if !console.file_tasks.is_empty() => {}
                next = stream.next() => {
                    idle.as_mut().reset(tokio::time::Instant::now() + IDLE_TIMEOUT);
                    let msg = match next {
                        None => return Ok(()),
                        Some(Ok(m)) => m,
                        Some(Err(e)) => {
                            debug!("receiving from the console failed: {e}");
                            return Ok(());
                        }
                    };
                    match msg {
                        WsMessage::Text(text) => console.handle(&text),
                        WsMessage::Binary(b) => {
                            if let Some((sid, stream, seq)) = parse_ack(&b) {
                                let _ = console.svc.ack(sid, stream, seq);
                            } else if let Some((sid, packet)) = parse_mic(&b) {
                                let _ = console.svc.mic(sid, packet);
                            } else if let Some((sid, generation, jpeg)) = parse_camera(&b) {
                                console.svc.camera(sid, generation, jpeg);
                            } else if let Some((req, data)) = parse_file(&b) {
                                console.local.reply(req, Reply::Data(data));
                            }
                        }
                        WsMessage::Close => return Ok(()),
                        WsMessage::Ping => {}
                    }
                }
            }
        }
    };

    tokio::select! {
        r = reader => r,
        () = writer => Ok(()),
        () = watch_auth => Ok(()),
        _ = overflow.notified() => Err(anyhow!("the console isn't receiving anymore")),
    }
}

pub type DecodeFrame = Arc<dyn Fn(&VideoHeader, &[u8], &mut Vec<u8>) + Send + Sync>;

struct Queued {
    decode: Option<(VideoHeader, DecodeFrame)>,
    message: WsMessage,
    permit: OwnedSemaphorePermit,
}

impl Queued {
    /// 队列只存压缩包。轮到写本机 WebSocket 才展开一帧，不阻塞 QUIC 读循环，
    /// 也不会有多个解码任务乱序写同一份参考图。
    async fn prepare(self) -> Result<(WsMessage, OwnedSemaphorePermit), tokio::task::JoinError> {
        let message = match (self.message, self.decode) {
            (WsMessage::Binary(b), Some((header, decode))) => {
                tokio::task::spawn_blocking(move || {
                    // ch 后是已经通过 VideoHeader::decode 的媒体包，包括可选扩展。
                    let split = 4 + airhand_proto::media::header_len(&b[4..]).unwrap();
                    let mut out = b[..split].to_vec();
                    decode(&header, &b[split..], &mut out);
                    WsMessage::Binary(out.into())
                })
                .await?
            }
            (other, _) => other,
        };
        Ok((message, self.permit))
    }
}

#[derive(Clone)]
struct Outbox {
    tx: mpsc::Sender<Queued>,
    overflow: Arc<Notify>,
    budget: Arc<Semaphore>,
    budget_total: usize,
}

impl Outbox {
    fn push(&self, message: WsMessage) -> Result<(), UiClosed> {
        self.push_video(message, None)
    }

    fn push_video(&self, message: WsMessage, decode: Option<(VideoHeader, DecodeFrame)>) -> Result<(), UiClosed> {
        let len = match &message {
            WsMessage::Text(t) => t.len(),
            WsMessage::Binary(b) => b.len(),
            WsMessage::Ping | WsMessage::Close => 0,
        };
        let permit = self
            .budget
            .clone()
            .try_acquire_many_owned(len.clamp(1, u32::MAX as usize) as u32)
            .map_err(|_| {
                self.overflow.notify_one();
                UiClosed
            })?;
        match self.tx.try_send(Queued { message, permit, decode }) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                self.overflow.notify_one();
                Err(UiClosed)
            }
            Err(TrySendError::Closed(_)) => Err(UiClosed),
        }
    }

    fn try_push_droppable(&self, message: WsMessage, max_queued_bytes: usize) -> bool {
        let len = match &message {
            WsMessage::Text(t) => t.len(),
            WsMessage::Binary(b) => b.len(),
            WsMessage::Ping | WsMessage::Close => 0,
        };
        let queued = self
            .budget_total
            .saturating_sub(self.budget.available_permits());
        if queued.saturating_add(len) > max_queued_bytes {
            return false;
        }
        let Ok(permit) = self
            .budget
            .clone()
            .try_acquire_many_owned(len.clamp(1, u32::MAX as usize) as u32)
        else {
            return false;
        };
        matches!(self.tx.try_send(Queued { message, permit, decode: None }), Ok(()))
    }

    fn json(&self, v: &impl Serialize) -> Result<(), UiClosed> {
        let text = serde_json::to_string(v).map_err(|_| UiClosed)?;
        self.push(WsMessage::Text(text))
    }

    fn reply(&self, id: Option<u32>, result: Result<Value, Problem>) {
        let Some(id) = id else { return };
        let (ok, err) = match result {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        };
        let _ = self.json(&Out::Reply { id, ok, err });
    }
}

struct DecodeJob {
    hdr: VideoHeader,
    hlen: usize,
    packet: Vec<u8>,
}

type NativeSessionMap = Arc<Mutex<HashMap<u32, Arc<Mutex<HashSet<Codec>>>>>>;

struct ConsoleUi {
    file_panel: bool,
    riv_factory: Option<fn() -> DecodeFrame>,
    riv: Mutex<HashMap<u8, DecodeFrame>>,
    video: Option<Arc<dyn NativeVideo>>,
    ch: u32,
    out: Outbox,
    factory: Option<DecoderFactory>,
    native_codecs: Arc<Mutex<HashSet<Codec>>>,
    dropped_until_key: Mutex<HashMap<u8, bool>>,
    worker_tx: Mutex<Option<std::sync::mpsc::SyncSender<DecodeJob>>>,
    bound_sid: Mutex<Option<(u32, NativeSessionMap)>>,
    _guard: Option<SessionGuard>,
}

impl ConsoleUi {
    fn new(
        ch: u32,
        out: Outbox,
        guard: Option<SessionGuard>,
        factory: Option<DecoderFactory>,
        initial_codecs: &[Codec],
        video: Option<Arc<dyn NativeVideo>>,
    ) -> Self {
        Self {
            video,
            ch,
            out,
            factory,
            file_panel: false,
            riv_factory: None,
            riv: Mutex::default(),
            native_codecs: Arc::new(Mutex::new(initial_codecs.iter().copied().collect())),
            dropped_until_key: Mutex::default(),
            worker_tx: Mutex::default(),
            bound_sid: Mutex::default(),
            _guard: guard,
        }
    }

    fn bind_sid(&self, sid: u32, sessions: &NativeSessionMap) {
        sessions
            .lock()
            .unwrap()
            .insert(sid, Arc::clone(&self.native_codecs));
        *self.bound_sid.lock().unwrap() = Some((sid, Arc::clone(sessions)));
    }

    fn ensure_worker(&self) -> Option<std::sync::mpsc::SyncSender<DecodeJob>> {
        let factory = self.factory?;
        let mut slot = self.worker_tx.lock().unwrap();
        if let Some(ref tx) = *slot {
            return Some(tx.clone());
        }
        let (tx, rx) = std::sync::mpsc::sync_channel::<DecodeJob>(32);
        let ch = self.ch;
        let out = self.out.clone();
        let native_codecs = Arc::clone(&self.native_codecs);
        match std::thread::Builder::new()
            .name(format!("native-dec-ch{ch}"))
            .spawn(move || {
                run_decode_worker(ch, out, factory, native_codecs, rx);
            }) {
            Ok(_) => {
                *slot = Some(tx.clone());
                Some(tx)
            }
            Err(e) => {
                warn!("failed to spawn native decode worker thread: {e}");
                None
            }
        }
    }
}

impl Drop for ConsoleUi {
    fn drop(&mut self) {
        if let Some(video) = &self.video { video.close(self.ch); }
        *self.worker_tx.lock().unwrap() = None;
        if let Some((sid, sessions)) = self.bound_sid.lock().unwrap().take() {
            sessions.lock().unwrap().remove(&sid);
        }
    }
}

fn run_decode_worker(
    ch: u32,
    out: Outbox,
    factory: DecoderFactory,
    native_codecs: Arc<Mutex<HashSet<Codec>>>,
    rx: std::sync::mpsc::Receiver<DecodeJob>,
) {
    let mut decoders: HashMap<(u8, Codec), Box<dyn NativeVideoDecoder>> = HashMap::new();
    let mut bad_codecs: HashSet<Codec> = HashSet::new();
    // Tracks (consecutive_errors, ever_succeeded) per (stream, codec).
    let mut health: HashMap<(u8, Codec), (u32, bool)> = HashMap::new();

    while let Ok(job) = rx.recv() {
        let codec = job.hdr.codec;
        if bad_codecs.contains(&codec) || !native_codecs.lock().unwrap().contains(&codec) {
            continue;
        }
        let key = (job.hdr.stream, codec);
        if !decoders.contains_key(&key) {
            match factory(codec) {
                Ok(dec) => {
                    decoders.insert(key, dec);
                }
                Err(e) => {
                    warn!(codec = ?codec, "native decoder creation failed: {e:#}");
                    bad_codecs.insert(codec);
                    native_codecs.lock().unwrap().remove(&codec);
                    let _ = out.json(&Out::Event {
                        ch,
                        event: &SessionEvent::NativeDecodeFailed {
                            codec,
                            reason: e.to_string(),
                        },
                    });
                    continue;
                }
            }
        }
        let Some(dec) = decoders.get_mut(&key) else {
            continue;
        };
        let payload = &job.packet[job.hlen..];
        match dec.decode(payload, job.hdr.key) {
            Ok(frames) => {
                let st = health.entry(key).or_insert((0, false));
                st.0 = 0;
                if !frames.is_empty() {
                    st.1 = true;
                }
                for frame in frames {
                    let expected = (frame.coded_width as usize)
                        .saturating_mul(frame.coded_height as usize)
                        .saturating_mul(3)
                        / 2;
                    if frame.nv12.len() != expected {
                        warn!(
                            got = frame.nv12.len(),
                            expected,
                            "native decoder returned unexpected NV12 buffer size"
                        );
                        continue;
                    }
                    let pkt = encode_raw_video_packet(
                        ch,
                        job.hdr.stream,
                        job.hdr.key,
                        job.hdr.seq,
                        job.hdr.capture_us,
                        &frame,
                    );
                    let _ = out.try_push_droppable(
                        WsMessage::Binary(Bytes::from(pkt)),
                        RAW_VIDEO_MAX_QUEUED_BYTES,
                    );
                }
            }
            Err(e) => {
                let st = health.entry(key).or_insert((0, false));
                st.0 += 1;
                if !st.1 || st.0 >= 3 {
                    warn!(codec = ?codec, errors = st.0, "native decoder failed permanently: {e:#}");
                    bad_codecs.insert(codec);
                    decoders.retain(|(_, c), _| *c != codec);
                    native_codecs.lock().unwrap().remove(&codec);
                    let _ = out.json(&Out::Event {
                        ch,
                        event: &SessionEvent::NativeDecodeFailed {
                            codec,
                            reason: e.to_string(),
                        },
                    });
                } else {
                    debug!(codec = ?codec, errors = st.0, "transient native decode error: {e:#}");
                    dec.reset();
                }
            }
        }
    }
}

impl SessionUi for ConsoleUi {
    fn file_panel(&self) -> bool {
        self.file_panel
    }

    fn native_video(&self, header: &VideoHeader, packet: Vec<u8>) -> Result<(), Vec<u8>> {
        match &self.video {
            Some(video) if header.stream == 0 && !matches!(header.codec, Codec::Riv | Codec::AV1High) => {
                video.submit(self.ch, header, packet)
            }
            _ => Err(packet),
        }
    }

    fn packet(&self, mut packet: Vec<u8>) -> Result<(), UiClosed> {
        if self.factory.is_some()
            && packet.first() == Some(&(Kind::Video as u8))
            && !self.native_codecs.lock().unwrap().is_empty()
        {
            if let (Some(hdr), Some(hlen)) = (
                VideoHeader::decode(&packet),
                airhand_proto::media::header_len(&packet),
            ) {
                if self.native_codecs.lock().unwrap().contains(&hdr.codec) {
                    if !hdr.key
                        && self
                            .dropped_until_key
                            .lock()
                            .unwrap()
                            .get(&hdr.stream)
                            .copied()
                            .unwrap_or(false)
                    {
                        return Ok(());
                    }
                    if let Some(tx) = self.ensure_worker() {
                        match tx.try_send(DecodeJob { hdr, hlen, packet }) {
                            Ok(()) => {
                                if hdr.key {
                                    self.dropped_until_key
                                        .lock()
                                        .unwrap()
                                        .insert(hdr.stream, false);
                                }
                            }
                            Err(std::sync::mpsc::TrySendError::Full(_)) => {
                                self.dropped_until_key
                                    .lock()
                                    .unwrap()
                                    .insert(hdr.stream, true);
                            }
                            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {}
                        }
                    }
                    return Ok(());
                }
            }
        }
        let mut decode = None;
        if let Some(open) = self.riv_factory
            && packet.first() == Some(&(Kind::Video as u8))
            && let Some(hdr) = VideoHeader::decode(&packet)
            && hdr.codec == Codec::Riv && hdr.stream < airhand_proto::MAX_STREAMS
            && airhand_proto::media::header_len(&packet).is_some()
        {
            let decoder = self.riv.lock().unwrap().entry(hdr.stream).or_insert_with(open).clone();
            decode = Some((hdr, decoder));
        }
        let len = packet.len();
        packet.resize(len + 4, 0);
        packet.copy_within(..len, 4);
        packet[..4].copy_from_slice(&self.ch.to_le_bytes());
        self.out.push_video(WsMessage::Binary(Bytes::from(packet)), decode)
    }

    fn event(&self, event: SessionEvent) -> Result<(), UiClosed> {
        self.out.json(&Out::Event {
            ch: self.ch,
            event: &event,
        })
    }
}

struct Console {
    svc: Arc<ControllerService>,
    local: Arc<LocalLink>,
    remote: Arc<Mutex<HashMap<(u32, u32), Arc<tokio::sync::Mutex<RemoteFile>>>>>,
    out: Outbox,
    info: Value,
    clipboard: Option<fn() -> Box<dyn ClipboardSync>>,
    session: Option<fn() -> SessionGuard>,
    video: Option<Arc<dyn NativeVideo>>,
    riv_decoder: Option<fn() -> DecodeFrame>,
    video_decoder: Option<DecoderFactory>,
    native_sessions: NativeSessionMap,
    connect_tasks: JoinSet<()>,
    file_tasks: JoinSet<()>,
}

impl Drop for Console {
    fn drop(&mut self) {
        self.local.close();
    }
}

enum Reply {
    Listed(Result<Vec<FileEntry>, FileError>),
    Data(Result<Bytes, FileError>),
}

struct LocalLink {
    out: Outbox,
    next: std::sync::atomic::AtomicU32,
    pending: Mutex<HashMap<u32, std::sync::mpsc::Sender<Reply>>>,
    closed: AtomicBool,
}

impl LocalLink {
    fn call(&self, msg: impl FnOnce(u32) -> Out<'static>) -> Option<Reply> {
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        let req = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = std::sync::mpsc::channel();
        {
            let mut pending = self.pending.lock().unwrap();
            if self.closed.load(Ordering::Acquire) || pending.len() >= MAX_LOCAL_PENDING {
                return None;
            }
            pending.insert(req, tx);
        }
        let sent = self.out.json(&msg(req)).is_ok();
        let got = sent.then(|| rx.recv_timeout(FILE_WAIT).ok()).flatten();
        self.pending.lock().unwrap().remove(&req);
        got
    }

    fn reply(&self, req: u32, r: Reply) {
        if let Some(tx) = self.pending.lock().unwrap().remove(&req) {
            let _ = tx.send(r);
        }
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.pending.lock().unwrap().clear();
    }
}

struct ConsoleFiles {
    link: Arc<LocalLink>,
    items: Vec<FileEntry>,
    known: Mutex<HashMap<Vec<String>, FileEntry>>,
}

impl Provider for ConsoleFiles {
    fn items(&self) -> Vec<FileEntry> {
        self.items.clone()
    }

    fn read_dir(&self, path: &[String]) -> Result<Vec<FileEntry>, FileError> {
        let p = path.to_vec();
        let got = self.link.call(|req| Out::FileList { req, path: p });
        let entries = match got {
            Some(Reply::Listed(r)) => r?,
            _ => return Err(FileError::Closed),
        };
        let mut known = self.known.lock().unwrap();
        for e in &entries {
            if e.path.is_empty() || !e.path.iter().all(|s| airhand_proto::files::valid_name(s)) {
                return Err(FileError::Invalid);
            }
            let mut full = path.to_vec();
            full.extend(e.path.iter().cloned());
            if !known.contains_key(&full) && known.len() >= MAX_KNOWN_FILES {
                return Err(FileError::TooMany);
            }
            known.insert(full, e.clone());
        }
        Ok(entries)
    }

    fn open(
        &self,
        path: &[String],
        offset: u64,
    ) -> Result<(Box<dyn std::io::Read + Send>, FileEntry), FileError> {
        let entry = match path {
            [one] => self.items.iter().find(|i| i.name() == one).cloned(),
            _ => self.known.lock().unwrap().get(path).cloned(),
        }
        .ok_or(FileError::NotFound)?;
        if entry.kind != FileKind::File {
            return Err(FileError::Invalid);
        }
        let reader = ConsoleReader {
            link: self.link.clone(),
            path: path.to_vec(),
            pos: offset,
            size: entry.size,
        };
        Ok((
            Box::new(reader),
            FileEntry {
                path: vec![entry.name().to_string()],
                ..entry
            },
        ))
    }
}

struct ConsoleReader {
    link: Arc<LocalLink>,
    path: Vec<String>,
    pos: u64,
    size: u64,
}

impl std::io::Read for ConsoleReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() || self.pos >= self.size {
            return Ok(0);
        }
        let len = (buf.len() as u64)
            .min(FILE_CHUNK as u64)
            .min(self.size - self.pos) as u32;
        let (path, offset) = (self.path.clone(), self.pos);
        let got = self.link.call(|req| Out::FileRead {
            req,
            path,
            offset,
            len,
        });
        match got {
            Some(Reply::Data(Ok(data))) => {
                let n = data.len().min(buf.len());
                buf[..n].copy_from_slice(&data[..n]);
                self.pos += n as u64;
                Ok(n)
            }
            Some(Reply::Data(Err(FileError::Denied))) => {
                Err(std::io::ErrorKind::PermissionDenied.into())
            }
            _ => Err(std::io::Error::other("the console didn't give the file")),
        }
    }
}

impl Console {
    fn handle(&mut self, text: &str) {
        while self.connect_tasks.try_join_next().is_some() {}
        while self.file_tasks.try_join_next().is_some() {}
        let req: Request = match serde_json::from_str(text) {
            Ok(r) => r,
            Err(e) => {
                debug!("bad message from the console: {e}");
                #[derive(Deserialize)]
                struct Id {
                    id: Option<u32>,
                }
                if let Ok(Id { id }) = serde_json::from_str(text) {
                    self.out.reply(id, Err(Problem::failed(e)));
                }
                return;
            }
        };
        let result = match req.call {
            Call::AppInfo => Ok(self.info.clone()),
            Call::VideoLayout {
                ch,
                generation,
                rect,
            } => {
                let out = self.out.clone();
                let notify = move |status| {
                    let _ = out.json(&Out::NativeVideo {
                        ch,
                        generation,
                        status,
                    });
                };
                match (&self.video, rect) {
                    (Some(video), Some(rect)) => {
                        video.layout(ch, generation, rect, Arc::new(notify))
                    }
                    (Some(video), None) => video.close(ch),
                    (None, Some(_)) => notify(VideoStatus::Failed),
                    (None, None) => {}
                }
                Ok(Value::Null)
            }
            Call::Connect {
                code,
                ch,
                clipboard,
                file_panel,
                opts,
            } => {
                if ch == FILE_CHANNEL {
                    self.out
                        .reply(req.id, Err(Problem::failed("reserved channel id")));
                    return;
                }
                if self.connect_tasks.len() >= MAX_CONNECTING {
                    self.out
                        .reply(req.id, Err(Problem::failed("too many pending connections")));
                    return;
                }
                // 只有普通远程桌面需要本机剪贴板。
                let frontend = match self.clipboard {
                    Some(new) if !opts.terminal && !opts.view_only && !opts.application => {
                        Frontend::Desktop {
                            clipboard: new(),
                            sync: clipboard,
                        }
                    }
                    _ => Frontend::Browser,
                };
                let (svc, out) = (self.svc.clone(), self.out.clone());
                let guard = self.session.map(|new| new());
                let riv_factory = self.riv_decoder;
                let factory = self.video_decoder;
                let native_sessions = Arc::clone(&self.native_sessions);
                let video = self.video.clone();
                let initial_codecs = opts.native_decode.clone();
                self.connect_tasks.spawn(async move {
                    let mut ui = ConsoleUi::new(
                        ch,
                        out.clone(),
                        guard,
                        factory,
                        &initial_codecs,
                        video,
                    );
                    ui.file_panel = file_panel;
                    ui.riv_factory = riv_factory;
                    let ui = Arc::new(ui);
                    let r = svc.connect(&code, opts, Arc::clone(&ui) as Arc<dyn SessionUi>, frontend).await;
                    if let Ok(ref info) = r {
                        ui.bind_sid(info.sid, &native_sessions);
                    }
                    out.reply(
                        req.id,
                        r.and_then(|info| serde_json::to_value(info).map_err(Problem::failed)),
                    );
                });
                return;
            }
            Call::Ping => Ok(Value::Null),
            Call::ForwardClipboard { source, sid, clip } =>
                self.svc.forward_clipboard(source, sid, clip).map(|_| Value::Null),
            Call::PrepareForward { sid, source, clip, entry } => {
                self.svc.session_files(source).and_then(|src| {
                    self.svc.session_files(sid).and_then(|dst| dst.prepare_forward(&src, clip, entry)
                        .map(Value::from).map_err(|_| Problem::failed("file transfer unavailable")))
                })
            }
            Call::PreparePicked { sid, entry } => {
                if entry.kind != FileKind::File || entry.path.len() != 1 || !airhand_proto::files::valid_name(entry.name()) {
                    return self.out.reply(req.id, Err(Problem::failed("invalid file")));
                }
                let provider = ConsoleFiles { link: self.local.clone(), items: vec![entry], known: Mutex::default() };
                self.svc.session_files(sid).and_then(|files| files.prepare_picked(Arc::new(provider))
                    .map(Value::from).map_err(|_| Problem::failed("file manager unavailable")))
            }
            Call::Disk { sid, remote, action } => {
                if self.file_tasks.len() >= MAX_FILE_TASKS {
                    return self.out.reply(req.id, Err(Problem::failed("busy")));
                }
                let files = match self.svc.session_files(sid) {
                    Ok(files) => files,
                    Err(e) => return self.out.reply(req.id, Err(e)),
                };
                let out = self.out.clone();
                self.file_tasks.spawn(async move {
                    let reply = files.disk_call(remote, action).await.unwrap_or_else(|error| {
                        airhand_proto::files::DiskReply { error: Some(error), ..Default::default() }
                    });
                    out.reply(req.id, serde_json::to_value(reply).map_err(Problem::failed));
                });
                return;
            }
            Call::OfferFiles { sid, items } => {
                if items.len() > airhand_proto::files::MAX_OFFER {
                    self.out
                        .reply(req.id, Err(Problem::failed("too many clipboard files")));
                    return;
                }
                let files = ConsoleFiles {
                    link: self.local.clone(),
                    items,
                    known: Mutex::default(),
                };
                self.svc
                    .offer_files(sid, Arc::new(files))
                    .map(|()| Value::Null)
            }
            Call::FileListed {
                req: r,
                entries,
                error,
            } => {
                self.local.reply(
                    r,
                    Reply::Listed(match error {
                        Some(e) => Err(e),
                        None => Ok(entries),
                    }),
                );
                return;
            }
            Call::RemoteList {
                sid,
                clip,
                path,
                recursive,
            } => {
                if self.file_tasks.len() >= MAX_FILE_TASKS {
                    self.out.reply(
                        req.id,
                        Err(Problem::failed("too many concurrent file operations")),
                    );
                    return;
                }
                let offer = match self.svc.remote_files(sid, clip) {
                    Ok(o) => o,
                    Err(e) => return self.out.reply(req.id, Err(e)),
                };
                let out = self.out.clone();
                self.file_tasks.spawn(async move {
                    let (entries, error) = match offer.list(&path, recursive).await {
                        Ok(e) => (e, None),
                        Err(e) => (Vec::new(), Some(e)),
                    };
                    out.reply(
                        req.id,
                        Ok(serde_json::json!({ "entries": entries, "error": error })),
                    );
                });
                return;
            }
            Call::RemoteRead {
                sid,
                clip,
                file,
                req: r,
                path,
                size,
                mtime,
                offset,
                len,
            } => {
                if self.file_tasks.len() >= MAX_FILE_TASKS {
                    let _ = self
                        .out
                        .push(WsMessage::Binary(file_message(r, Err(FileError::Busy))));
                    return;
                }
                let opened = {
                    let mut remote = self.remote.lock().unwrap();
                    match remote.get(&(sid, file)) {
                        Some(f) => Ok(f.clone()),
                        None => {
                            if remote.len() >= MAX_REMOTE_FILES {
                                remote.retain(|&(s, _), _| self.svc.has_session(s));
                            }
                            if remote.len() >= MAX_REMOTE_FILES {
                                Err(FileError::TooMany)
                            } else {
                                self.svc
                                    .remote_files(sid, clip)
                                    .map(|o| {
                                        let f = Arc::new(tokio::sync::Mutex::new(
                                            o.open(path, size, mtime),
                                        ));
                                        remote.insert((sid, file), f.clone());
                                        f
                                    })
                                    .map_err(|_| FileError::Expired)
                            }
                        }
                    }
                };
                let out = self.out.clone();
                self.file_tasks.spawn(async move {
                    let f = match opened {
                        Ok(f) => f,
                        Err(err) => {
                            let _ = out.push(WsMessage::Binary(file_message(r, Err(err))));
                            return;
                        }
                    };
                    let mut f = f.lock().await;
                    f.seek(offset);
                    let mut buf = vec![0u8; len.min(FILE_CHUNK) as usize];
                    let mut got = 0;
                    let mut error = None;
                    while got < buf.len() {
                        match f.read(&mut buf[got..]).await {
                            Ok(0) => break,
                            Ok(n) => got += n,
                            Err(e) => {
                                error = Some(e);
                                break;
                            }
                        }
                    }
                    let msg = match error {
                        Some(e) => file_message(r, Err(e)),
                        None => file_message(r, Ok(&buf[..got])),
                    };
                    let _ = out.push(WsMessage::Binary(msg));
                });
                return;
            }
            Call::RemoteClose { sid, file } => {
                self.remote.lock().unwrap().remove(&(sid, file));
                Ok(Value::Null)
            }
            Call::NativeDecode { sid, codecs } => {
                if let Some(set) = self.native_sessions.lock().unwrap().get(&sid) {
                    *set.lock().unwrap() = codecs.into_iter().collect();
                }
                Ok(Value::Null)
            }
            Call::Session(c) => {
                if let Command::Disconnect { sid } = &c {
                    self.remote.lock().unwrap().retain(|&(s, _), _| s != *sid);
                }
                self.svc.command(c).map(|()| Value::Null)
            }
        };
        self.out.reply(req.id, result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_proto::session::{Codec, InputEvent, QualitySettings};
    use serde_json::json;
    use std::convert::Infallible;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    #[test]
    fn binary_acks() {
        assert_eq!(
            parse_ack(&[1, 3, 0, 0, 0, 0x2a, 1, 0, 0, 2]),
            Some((3, 2, 298))
        );
        assert_eq!(
            parse_ack(&[1, 3, 0, 0, 0, 0x2a, 1, 0, 0]),
            Some((3, 0, 298))
        );
        assert_eq!(parse_ack(&[2, 3, 0, 0, 0, 0x2a, 1, 0, 0]), None);
        assert_eq!(parse_ack(&[2, 3, 0, 0, 0, 0x2a, 1, 0, 0, 0]), None);
        assert_eq!(parse_ack(&[1, 3, 0, 0, 0, 0x2a, 1, 0, 0, 0, 0]), None);
        assert_eq!(parse_ack(&[1, 3, 0, 0, 0]), None);
        assert_eq!(parse_ack(&[]), None);
    }

    #[test]
    fn binary_mic_packets() {
        let b = Bytes::from_static(&[2, 3, 1, 0, 0, 9, 8, 7]);
        let (sid, packet) = parse_mic(&b).unwrap();
        assert_eq!((sid, &packet[..]), (259, &[9u8, 8, 7][..]));
        assert_eq!(packet.as_ptr(), b[5..].as_ptr());
        assert_eq!(
            parse_mic(&Bytes::from_static(&[2, 3, 0, 0, 0]))
                .unwrap()
                .1
                .len(),
            0
        );
        assert!(parse_mic(&Bytes::from_static(&[2, 3, 0, 0])).is_none());
        assert!(parse_mic(&Bytes::from_static(&[1, 3, 0, 0, 0, 1, 0, 0, 0])).is_none());
        assert!(parse_mic(&Bytes::new()).is_none());
    }

    #[test]
    fn binary_file_data() {
        let b = Bytes::from_static(&[3, 7, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 1, 2]);
        let (req, data) = parse_file(&b).unwrap();
        assert_eq!((req, data.unwrap().as_ref()), (7, &[1u8, 2][..]));
        let b = Bytes::from_static(&[3, 7, 0, 0, 0, 4, 0, 0, 0]);
        assert_eq!(parse_file(&b).unwrap().1, Err(FileError::TooLarge));
        assert!(parse_file(&Bytes::from_static(&[3, 7, 0, 0, 0])).is_none());
        let m = file_message(9, Ok(b"ab"));
        assert_eq!(
            &m[..],
            [
                0xff, 0xff, 0xff, 0xff, 9, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, b'a', b'b'
            ]
        );
        let m = file_message(9, Err(FileError::Changed));
        assert_eq!(&m[8..], [2, 0, 0, 0]);
    }

    #[test]
    fn console_files_ask_the_console() {
        use airhand_proto::files::FileKind;
        let (out, mut rx) = outbox(16, 1 << 20);
        let link = Arc::new(LocalLink {
            out,
            next: std::sync::atomic::AtomicU32::new(1),
            pending: Mutex::default(),
            closed: AtomicBool::new(false),
        });
        let item = |path: &[&str], kind, size| FileEntry {
            path: path.iter().map(|s| s.to_string()).collect(),
            kind,
            size,
            mtime: None,
            target: None,
        };
        let files = Arc::new(ConsoleFiles {
            link: link.clone(),
            items: vec![item(&["d"], FileKind::Dir, 0)],
            known: Mutex::default(),
        });
        let f = files.clone();
        let worker = std::thread::spawn(move || {
            let listed = f.read_dir(&["d".to_string()]).unwrap();
            assert_eq!(listed[0].name(), "x.txt");
            let (mut r, e) = f.open(&["d".into(), "x.txt".into()], 1).unwrap();
            assert_eq!(e.size, 5);
            let mut out = Vec::new();
            std::io::Read::read_to_end(&mut r, &mut out).unwrap();
            out
        });
        let next = |rx: &mut mpsc::Receiver<Queued>| -> Value {
            let q = rx.blocking_recv().unwrap();
            let WsMessage::Text(t) = q.message else {
                panic!()
            };
            serde_json::from_str(&t).unwrap()
        };
        let m = next(&mut rx);
        assert_eq!(m["type"], "fileList");
        assert_eq!(m["path"], json!(["d"]));
        let req: Request = serde_json::from_value(json!({
            "cmd": "fileListed", "req": m["req"],
            "entries": [{ "path": ["x.txt"], "kind": "file", "size": 5, "mtime": null }]
        }))
        .unwrap();
        let Call::FileListed {
            req: r, entries, ..
        } = req.call
        else {
            panic!()
        };
        link.reply(r, Reply::Listed(Ok(entries)));
        let m = next(&mut rx);
        assert_eq!(
            (m["type"].as_str(), m["offset"].as_u64(), m["len"].as_u64()),
            (Some("fileRead"), Some(1), Some(4))
        );
        link.reply(
            m["req"].as_u64().unwrap() as u32,
            Reply::Data(Ok(Bytes::from_static(b"ello"))),
        );
        assert_eq!(worker.join().unwrap(), b"ello");
    }

    fn outbox(messages: usize, bytes: usize) -> (Outbox, mpsc::Receiver<Queued>) {
        let (tx, rx) = mpsc::channel(messages);
        let out = Outbox {
            tx,
            overflow: Arc::new(Notify::new()),
            budget: Arc::new(Semaphore::new(bytes)),
            budget_total: bytes,
        };
        (out, rx)
    }

    #[tokio::test]
    async fn media_envelope_reuses_the_decrypted_buffer() {
        let (out, mut rx) = outbox(1, 1024);
        let ui = ConsoleUi::new(7, out, None, None, &[], None);
        let mut packet = Vec::with_capacity(3 + airhand_proto::handshake::SEAL_OVERHEAD);
        packet.extend_from_slice(&[1, 2, 3]);
        let ptr = packet.as_ptr();
        ui.packet(packet).unwrap();
        let WsMessage::Binary(bytes) = rx.recv().await.unwrap().message else {
            panic!()
        };
        assert_eq!(bytes.as_ref(), &[7, 0, 0, 0, 1, 2, 3]);
        assert_eq!(bytes.as_ptr(), ptr);
    }

    #[tokio::test]
    async fn outbox_limits_bytes_and_releases_budget_on_drop() {
        let (out, mut rx) = outbox(8, 10);
        let six = || WsMessage::Binary(Bytes::from_static(b"123456"));
        out.push(six()).unwrap();
        assert!(out.push(six()).is_err());
        drop(rx.recv().await);
        out.push(six()).unwrap();
    }

    #[test]
    fn parse_requests() {
        let r: Request = serde_json::from_value(json!({
            "id": 7, "cmd": "connect", "code": "123 456", "ch": 3, "audio": true, "clipboard": true,
            "settings": { "fps": 60, "bitrateKbps": 8000, "maxShort": 1080, "adaptive": true, "codec": "av1" }
        }))
        .unwrap();
        assert_eq!(r.id, Some(7));
        let Call::Connect {
            code,
            ch,
            clipboard,
            opts,
            ..
        } = r.call
        else {
            panic!("{:?}", r.call)
        };
        assert_eq!((code.as_str(), ch, clipboard), ("123 456", 3, true));
        assert_eq!(
            (opts.resume, opts.host_key, opts.pairing),
            (None, None, None)
        );
        assert_eq!(
            opts.settings,
            QualitySettings {
                fps: 60,
                bitrate_kbps: 8000,
                max_short: 1080,
                adaptive: true,
                codec: Codec::AV1,
                draw_cursor: false,
                video_paused: false,
                riv_video_mask: 0,
            }
        );
        assert!(opts.audio);

        let fixture: Value = serde_json::from_str(include_str!("../tests/protocol.json")).unwrap();
        let mut connect = fixture["connectOptions"].clone();
        connect["id"] = json!(8);
        connect["cmd"] = json!("connect");
        connect["code"] = json!("123456");
        connect["ch"] = json!(4);
        let r: Request = serde_json::from_value(connect).unwrap();
        let Call::Connect {
            opts, clipboard, ..
        } = r.call
        else {
            panic!("{:?}", r.call)
        };
        assert!(!clipboard);
        assert_eq!(
            opts,
            serde_json::from_value::<ConnectOptions>(fixture["connectOptions"].clone()).unwrap()
        );
        assert!(opts.resume.is_some() && opts.host_key.is_some() && opts.pairing.is_some());

        let r: Request = serde_json::from_value(json!({
            "cmd": "input", "sid": 1,
            "events": [{ "type": "mouseMove", "x": 0.5, "y": 0.25 }, { "type": "mouseDelta", "dx": -2, "dy": 3 }, { "type": "releaseAll" }]
        }))
        .unwrap();
        assert_eq!(r.id, None);
        let Call::Session(Command::Input { sid: 1, events }) = r.call else {
            panic!("{:?}", r.call)
        };
        assert_eq!(
            events,
            vec![
                InputEvent::MouseMove {
                    x: 0.5,
                    y: 0.25,
                    stream: 0
                },
                InputEvent::MouseDelta { dx: -2, dy: 3 },
                InputEvent::ReleaseAll
            ]
        );

        let r: Request = serde_json::from_str(r#"{"id":1,"cmd":"appInfo"}"#).unwrap();
        assert!(matches!(r.call, Call::AppInfo));
        let r: Request = serde_json::from_str(r#"{"cmd":"ack","sid":2,"seq":99}"#).unwrap();
        assert!(matches!(
            r.call,
            Call::Session(Command::Ack {
                sid: 2,
                seq: 99,
                stream: 0
            })
        ));
        let r: Request = serde_json::from_str(r#"{"id":4,"cmd":"ping"}"#).unwrap();
        assert!(matches!(r.call, Call::Ping));
        assert!(serde_json::from_str::<Request>(r#"{"id":1,"cmd":"nope"}"#).is_err());

        for c in fixture["commands"].as_array().unwrap() {
            let mut with_id = c.clone();
            with_id["id"] = json!(9);
            let r: Request = serde_json::from_value(with_id).unwrap_or_else(|e| panic!("{c}: {e}"));
            assert_eq!(r.id, Some(9));
            assert!(matches!(r.call, Call::Session(_)), "{c}");
        }
    }

    #[test]
    fn output_shape() {
        let v = |o: &Out| serde_json::to_value(o).unwrap();
        assert_eq!(
            v(&Out::Reply {
                id: 1,
                ok: Some(Value::Null),
                err: None
            }),
            json!({ "type": "reply", "id": 1, "ok": null })
        );
        assert_eq!(
            v(&Out::Reply {
                id: 2,
                ok: None,
                err: Some(Problem::CodeNotFound)
            }),
            json!({ "type": "reply", "id": 2, "err": { "kind": "codeNotFound" } })
        );
        assert_eq!(
            v(&Out::Server {
                state: &ServerState::Connected
            }),
            json!({ "type": "server", "state": { "state": "connected" } })
        );
        assert_eq!(
            v(&Out::Event {
                ch: 3,
                event: &SessionEvent::Clipboard { text: "x".into() }
            }),
            json!({ "type": "event", "ch": 3, "event": { "type": "clipboard", "text": "x" } })
        );
        assert_eq!(
            v(&Out::HostOnline { code: 123_456 }),
            json!({ "type": "hostOnline", "code": 123_456 })
        );
    }

    struct Pipe {
        rx: mpsc::UnboundedReceiver<WsMessage>,
        tx: mpsc::UnboundedSender<WsMessage>,
    }

    impl Stream for Pipe {
        type Item = Result<WsMessage, Infallible>;
        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            self.rx.poll_recv(cx).map(|m| m.map(Ok))
        }
    }

    impl Sink<WsMessage> for Pipe {
        type Error = Infallible;
        fn poll_ready(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
            Poll::Ready(Ok(()))
        }
        fn start_send(self: Pin<&mut Self>, m: WsMessage) -> Result<(), Infallible> {
            let _ = self.tx.send(m);
            Ok(())
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
            Poll::Ready(Ok(()))
        }
        fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn serves_a_console() {
        let (to_console, mut from_service) = mpsc::unbounded_channel();
        let (to_service, from_console) = mpsc::unbounded_channel();
        let pipe = Pipe {
            rx: from_console,
            tx: to_console,
        };
        let link = Arc::new(LinkConfig::new("127.0.0.1:9", "", "test", "test").unwrap());
        let setup = Setup {
            link,
            identity: Identity::generate(),
            info: json!({ "version": "1" }),
            report: None,
            clipboard: None,
            session: None,
            video: None,
            riv_decoder: None,
            video_decoder: None,
            auth: None,
            meta: None,
        };
        let served = tokio::spawn(serve(pipe, setup));
        let mut next = async || match from_service.recv().await.unwrap() {
            WsMessage::Text(t) => serde_json::from_str::<Value>(&t).unwrap(),
            m => panic!("{m:?}"),
        };
        assert_eq!(
            next().await,
            json!({ "type": "server", "state": { "state": "connecting" } })
        );
        for m in [
            r#"{"id":1,"cmd":"appInfo"}"#,
            r#"{"id":2,"cmd":"ping"}"#,
            r#"{"id":3,"cmd":"keyframe","sid":9}"#,
            r#"{"id":4,"cmd":"nope"}"#,
            r#"{"cmd":"input","sid":9,"events":[]}"#,
            r#"{"id":5,"cmd":"ping"}"#,
        ] {
            to_service.send(WsMessage::Text(m.into())).unwrap();
        }
        to_service
            .send(WsMessage::Binary(Bytes::from_static(&[
                1, 9, 0, 0, 0, 1, 0, 0, 0,
            ])))
            .unwrap();
        let mut replies = Vec::new();
        while replies.len() < 5 {
            let m = next().await;
            if m["type"] == "reply" {
                replies.push(m);
            }
        }
        assert_eq!(
            replies[0],
            json!({ "type": "reply", "id": 1, "ok": { "version": "1" } })
        );
        assert_eq!(replies[1], json!({ "type": "reply", "id": 2, "ok": null }));
        assert_eq!(
            replies[2],
            json!({ "type": "reply", "id": 3, "err": { "kind": "noSession" } })
        );
        assert_eq!(
            (&replies[3]["id"], &replies[3]["err"]["kind"]),
            (&json!(4), &json!("failed"))
        );
        assert_eq!(replies[4], json!({ "type": "reply", "id": 5, "ok": null }));
        to_service.send(WsMessage::Close).unwrap();
        served.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn session_guards_follow_connections() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static HELD: AtomicUsize = AtomicUsize::new(0);
        static MADE: AtomicUsize = AtomicUsize::new(0);
        struct Held;
        impl Drop for Held {
            fn drop(&mut self) {
                HELD.fetch_sub(1, Ordering::SeqCst);
            }
        }
        fn guard() -> SessionGuard {
            MADE.fetch_add(1, Ordering::SeqCst);
            HELD.fetch_add(1, Ordering::SeqCst);
            Box::new(Held)
        }

        let (to_console, mut from_service) = mpsc::unbounded_channel();
        let (to_service, from_console) = mpsc::unbounded_channel();
        let pipe = Pipe {
            rx: from_console,
            tx: to_console,
        };
        let link = Arc::new(LinkConfig::new("127.0.0.1:9", "", "test", "test").unwrap());
        let setup = Setup {
            link,
            identity: Identity::generate(),
            info: json!({}),
            report: None,
            clipboard: None,
            session: Some(guard),
            video: None,
            riv_decoder: None,
            video_decoder: None,
            auth: None,
            meta: None,
        };
        let served = tokio::spawn(serve(pipe, setup));
        to_service
            .send(WsMessage::Text(
                r#"{"id":1,"cmd":"connect","code":"123456","ch":1}"#.into(),
            ))
            .unwrap();
        let reply = loop {
            let WsMessage::Text(t) = from_service.recv().await.unwrap() else {
                continue;
            };
            let m: Value = serde_json::from_str(&t).unwrap();
            if m["type"] == "reply" {
                break m;
            }
        };
        assert_eq!(reply["err"]["kind"], json!("notConnected"));
        assert_eq!(MADE.load(Ordering::SeqCst), 1);
        assert_eq!(HELD.load(Ordering::SeqCst), 0);
        to_service.send(WsMessage::Close).unwrap();
        served.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn reserved_file_channel_is_rejected_on_connect() {
        let (to_console, mut from_service) = mpsc::unbounded_channel();
        let (to_service, from_console) = mpsc::unbounded_channel();
        let pipe = Pipe {
            rx: from_console,
            tx: to_console,
        };
        let link = Arc::new(LinkConfig::new("127.0.0.1:9", "", "test", "test").unwrap());
        let setup = Setup {
            link,
            identity: Identity::generate(),
            info: json!({}),
            report: None,
            clipboard: None,
            session: None,
            video: None,
            riv_decoder: None,
            video_decoder: None,
            auth: None,
            meta: None,
        };
        let served = tokio::spawn(serve(pipe, setup));
        to_service
            .send(WsMessage::Text(format!(
                r#"{{"id":1,"cmd":"connect","code":"123456","ch":{FILE_CHANNEL}}}"#
            )))
            .unwrap();
        let reply = loop {
            let WsMessage::Text(t) = from_service.recv().await.unwrap() else {
                continue;
            };
            let m: Value = serde_json::from_str(&t).unwrap();
            if m["type"] == "reply" {
                break m;
            }
        };
        assert_eq!(reply["err"]["kind"], json!("failed"));
        to_service.send(WsMessage::Close).unwrap();
        served.await.unwrap().unwrap();
    }

    #[test]
    fn console_files_reject_non_file_open_and_known_overflow() {
        let (out, mut rx) = outbox(16, 1 << 20);
        let link = Arc::new(LocalLink {
            out,
            next: std::sync::atomic::AtomicU32::new(1),
            pending: Mutex::default(),
            closed: AtomicBool::new(false),
        });
        let dir_entry = FileEntry {
            path: vec!["folder".into()],
            kind: FileKind::Dir,
            size: 0,
            mtime: None,
            target: None,
        };
        let files = Arc::new(ConsoleFiles {
            link: link.clone(),
            items: vec![dir_entry],
            known: Mutex::default(),
        });
        assert!(matches!(
            files.open(&["folder".into()], 0),
            Err(FileError::Invalid)
        ));

        {
            let mut known = files.known.lock().unwrap();
            for i in 0..MAX_KNOWN_FILES {
                known.insert(
                    vec![format!("f{i}")],
                    FileEntry {
                        path: vec![format!("f{i}")],
                        kind: FileKind::File,
                        size: 1,
                        mtime: None,
                        target: None,
                    },
                );
            }
        }
        let f = files.clone();
        let worker = std::thread::spawn(move || f.read_dir(&["d".into()]));
        let q = rx.blocking_recv().unwrap();
        let WsMessage::Text(t) = q.message else {
            panic!()
        };
        let m: Value = serde_json::from_str(&t).unwrap();
        link.reply(
            m["req"].as_u64().unwrap() as u32,
            Reply::Listed(Ok(vec![FileEntry {
                path: vec!["overflow.txt".into()],
                kind: FileKind::File,
                size: 1,
                mtime: None,
                target: None,
            }])),
        );
        assert!(matches!(worker.join().unwrap(), Err(FileError::TooMany)));
        link.close();
        assert!(matches!(files.read_dir(&["d".into()]), Err(FileError::Closed)));
    }

    #[test]
    fn local_link_close_wakes_blocked_caller_immediately() {
        let (out, mut rx) = outbox(16, 1 << 20);
        let link = Arc::new(LocalLink {
            out,
            next: std::sync::atomic::AtomicU32::new(1),
            pending: Mutex::default(),
            closed: AtomicBool::new(false),
        });
        let link2 = link.clone();
        let worker = std::thread::spawn(move || link2.call(|req| Out::FileList { req, path: vec![] }));
        assert!(rx.blocking_recv().is_some());
        let start = std::time::Instant::now();
        link.close();
        assert!(worker.join().unwrap().is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(link.call(|req| Out::FileList { req, path: vec![] }).is_none());
    }

    #[test]
    fn raw_video_packet_encoding_and_native_decode_parse() {
        let frame = DecodedFrame {
            coded_width: 4,
            coded_height: 2,
            display_width: 4,
            display_height: 2,
            nv12: vec![0xaa; 12],
        };
        let pkt = encode_raw_video_packet(9, 1, true, 42, 123_456, &frame);
        assert_eq!(pkt.len(), 4 + RAW_HEADER_LEN + 12);
        assert_eq!(u32::from_le_bytes(pkt[0..4].try_into().unwrap()), 9);
        assert_eq!(pkt[4], RAW_VIDEO);
        assert_eq!(pkt[5], 1);
        assert_eq!(pkt[6], RAW_PIX_NV12);
        assert_eq!(pkt[7], 1);
        assert_eq!(u32::from_le_bytes(pkt[8..12].try_into().unwrap()), 42);
        assert_eq!(u64::from_le_bytes(pkt[12..20].try_into().unwrap()), 123_456);
        assert_eq!(u32::from_le_bytes(pkt[20..24].try_into().unwrap()), 4);
        assert_eq!(u32::from_le_bytes(pkt[24..28].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(pkt[28..32].try_into().unwrap()), 4);
        assert_eq!(u32::from_le_bytes(pkt[32..36].try_into().unwrap()), 2);
        assert!(pkt[36..].iter().all(|&b| b == 0xaa));

        let req: Request = serde_json::from_value(json!({
            "id": 11,
            "cmd": "nativeDecode",
            "sid": 5,
            "codecs": ["h265"]
        }))
        .unwrap();
        assert_eq!(req.id, Some(11));
        assert!(matches!(
            req.call,
            Call::NativeDecode { sid: 5, ref codecs } if codecs == &[Codec::H265]
        ));
    }

    #[tokio::test]
    async fn outbox_try_push_droppable_respects_budget_without_overflow() {
        let (out, mut rx) = outbox(4, 16);
        let msg = |len: usize| WsMessage::Binary(Bytes::from(vec![0u8; len]));
        assert!(out.try_push_droppable(msg(8), 10));
        // 8 queued + 4 = 12 > max_queued_bytes(10) => dropped cleanly
        assert!(!out.try_push_droppable(msg(4), 10));
        // Reliable push still succeeds within total budget(16) and overflow was NOT triggered
        out.push(msg(4)).unwrap();
        drop(rx.recv().await);
        drop(rx.recv().await);
        assert!(out.try_push_droppable(msg(6), 10));
    }

    #[tokio::test]
    async fn native_decode_worker_emits_raw_and_falls_back_on_error() {
        struct MockDec {
            fail: bool,
        }
        impl NativeVideoDecoder for MockDec {
            fn decode(&mut self, data: &[u8], _keyframe: bool) -> Result<Vec<DecodedFrame>> {
                if self.fail || data == b"bad" {
                    bail!("mock hw fail");
                }
                Ok(vec![DecodedFrame {
                    coded_width: 2,
                    coded_height: 2,
                    display_width: 2,
                    display_height: 2,
                    nv12: vec![1, 2, 3, 4, 5, 6],
                }])
            }
            fn reset(&mut self) {}
        }
        fn mock_factory(codec: Codec) -> Result<Box<dyn NativeVideoDecoder>> {
            match codec {
                Codec::H265 => Ok(Box::new(MockDec { fail: false })),
                _ => Ok(Box::new(MockDec { fail: true })),
            }
        }

        let make_video = |codec: Codec, seq: u32, payload: &[u8]| -> Vec<u8> {
            let hdr = VideoHeader {
                seq,
                stream: 0,
                key: true,
                codec,
                width: 2,
                height: 2,
                capture_us: 99,
                reference: None,
            }
            .encode();
            let mut pkt = Vec::from(&hdr[..]);
            pkt.extend_from_slice(payload);
            pkt
        };

        let (out, mut rx) = outbox(16, 4096);
        let ui = ConsoleUi::new(3, out, None, Some(mock_factory), &[Codec::H265], None);

        // H.265 goes through native decoder -> emits RAW_VIDEO (kind=4)
        ui.packet(make_video(Codec::H265, 10, b"ok")).unwrap();
        let m1 = rx.recv().await.unwrap();
        let WsMessage::Binary(b1) = m1.message else {
            panic!()
        };
        assert_eq!(b1[0], 3);
        assert_eq!(b1[4], RAW_VIDEO);
        assert_eq!(&b1[4 + RAW_HEADER_LEN..], &[1, 2, 3, 4, 5, 6]);

        // H.264 is NOT in native_codecs -> passes straight through untouched as VIDEO (kind=1)
        ui.packet(make_video(Codec::H264, 11, b"pass")).unwrap();
        let m2 = rx.recv().await.unwrap();
        let WsMessage::Binary(b2) = m2.message else {
            panic!()
        };
        assert_eq!(b2[4], 1);

        // 3 consecutive H.265 decode errors trigger NativeDecodeFailed and remove H265 from native_codecs
        for seq in 12..15 {
            ui.packet(make_video(Codec::H265, seq, b"bad")).unwrap();
        }
        let m3 = loop {
            if let WsMessage::Text(t) = rx.recv().await.unwrap().message {
                break serde_json::from_str::<Value>(&t).unwrap();
            }
        };
        assert_eq!(m3["type"], json!("event"));
        assert_eq!(m3["event"]["type"], json!("nativeDecodeFailed"));
        assert_eq!(m3["event"]["codec"], json!("h265"));
        assert!(!ui.native_codecs.lock().unwrap().contains(&Codec::H265));

        // Next H.265 packet now passes straight through for WebCodecs/downgrade handling
        ui.packet(make_video(Codec::H265, 15, b"raw")).unwrap();
        let WsMessage::Binary(b4) = rx.recv().await.unwrap().message else {
            panic!()
        };
        assert_eq!(b4[4], 1);
    }
}
