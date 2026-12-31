mod cursor;
mod link;
mod queue;
mod receiver;
mod session;

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::direct;
use crate::files::{Files, Provider, RemoteOffer};
use crate::lanes::Router;
use crate::secure::{self, Identity, InitiatorParams};
use crate::tasks::OwnedTask;
use crate::wire::{read_msg, write_msg};
use airhand_proto::debug::{
    ControllerFrontendDebug, ControllerSessionDebug, PeerDebugEnvelope,
};
use airhand_proto::files::FileMsg;
use airhand_proto::framing;
use airhand_proto::handshake::{
    ControllerIntro, DeviceAction, PublicKey, SEAL_OVERHEAD, SessionMode,
};
use airhand_proto::media;
use airhand_proto::session::{
    ControllerMsg, DeviceActionStatus, HostMsg, InputEvent, MAX_CLIPBOARD_TEXT, QualitySettings,
    StreamView,
};
use airhand_proto::signal::{
    ClientMsg, NodeLatency, RelayNodeSummary, ResumeToken, ServerMsg, SessionGrant,
};
use airhand_proto::terminal::{Resume, TermRequest, TermSize};
use airhand_proto::{MAX_SIGNAL_MSG, Role};
use anyhow::{Result, anyhow};
use bytes::Bytes;
use quinn::{Connection, Endpoint};
use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{AbortHandle, JoinHandle};
use tracing::{debug, info, warn};

use crate::net::{self, LinkConfig, Reconnect, Report};
use crate::port_forward::{PortForwardController, PortRule};
use crate::{Problem, ServerState};
pub use link::{Established, establish, establish_with_relays, establish_with_relays_uplink};
pub use receiver::{FromHost, HostReceiver};
pub use session::{NoticeView, SessionEvent, SessionUi, UiClosed};

pub const CLIPBOARD_POLL: Duration = Duration::from_millis(300);

const BULK_QUEUE: usize = 4;
const MIC_QUEUE: usize = 16;
const HOLD_INPUT: Duration = Duration::from_secs(1);
const MAX_HELD_INPUT: usize = 256;
const TERM_IN_QUEUE: usize = 32;
const MAX_QUEUED_TERM_BYTES: usize = 2 * MAX_TERMINAL_INPUT;

struct ControllerPeer(Mutex<Option<(queue::Sender, mpsc::Sender<Bytes>)>>);

impl crate::files::Peer for ControllerPeer {
    fn send(&self, msg: FileMsg) -> bool {
        let Some((tx, bulk)) = self.0.lock().unwrap().clone() else {
            return false;
        };
        let msg = ControllerMsg::Files(Some(msg));
        match msg.lane() {
            airhand_proto::SessionLane::Bulk => {
                let b = framing::encode_with_spare(&msg, SEAL_OVERHEAD);
                b.len() <= airhand_proto::MAX_BULK_MSG && bulk.try_send(Bytes::from(b)).is_ok()
            }
            _ => tx.send(msg).is_ok(),
        }
    }

    fn close(&self) {
        self.0.lock().unwrap().take();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clip {
    Text(String),
    /// 图片本身：多个会话共用一次后台 PNG 编码与像素哈希（哈希只用来抑制本机回声，不发给对方）。
    Image {
        png: Bytes,
        pixel_hash: u64,
    },
    Files(Vec<std::path::PathBuf>),
}

pub trait ClipboardSync: Send + 'static {
    fn local_disk(&self) -> Option<Arc<dyn crate::files::disk::Disk>> { None }

    fn poll(&mut self) -> Option<Clip>;
    fn apply(&self, text: String);
    fn apply_files(&self, offer: RemoteOffer) {
        offer.ready();
    }
    fn changes(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        None
    }
}

pub enum Frontend {
    Desktop {
        clipboard: Box<dyn ClipboardSync>,
        sync: bool,
    },
    Browser,
}

pub type HostOnline = Arc<dyn Fn(u32) + Send + Sync>;

#[derive(Clone, PartialEq, Deserialize)]
#[serde(tag = "cmd", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Command {
    Camera { sid: u32, generation: u32 },
    Annotate { sid: u32, generation: u32, action: airhand_proto::session::Annotation },
    Input {
        sid: u32,
        events: Vec<InputEvent>,
    },
    Settings {
        sid: u32,
        settings: QualitySettings,
    },
    Keyframe {
        sid: u32,
        #[serde(default)]
        stream: u8,
    },
    /// 应用会话：选择一个窗口、停止采集并刷新列表，或调整已选窗口的大小。
    Application {
        sid: u32,
        window: Option<u32>,
        size: Option<[u32; 2]>,
    },
    Display {
        sid: u32,
        index: u8,
    },
    View {
        sid: u32,
        streams: Vec<StreamView>,
    },
    Audio {
        sid: u32,
        enabled: bool,
    },
    /// 只静音被控端的默认输出，和本机要不要播放声音无关
    HostMute {
        sid: u32,
        on: bool,
    },
    Mic {
        sid: u32,
        enabled: bool,
    },
    Privacy {
        sid: u32,
        on: bool,
    },
    VirtualDisplay {
        sid: u32,
        #[serde(default)]
        on: bool,
        #[serde(default)]
        width: u32,
        #[serde(default)]
        height: u32,
        #[serde(default)]
        scale: Option<u16>,
        position: Option<u8>,
    },
    UnlockPin {
        sid: u32,
        pin: String,
    },
    Clipboard {
        sid: u32,
        text: String,
    },
    ClipboardSync {
        sid: u32,
        enabled: bool,
    },
    ClipboardCleared {
        sid: u32,
    },
    Ack {
        sid: u32,
        seq: u32,
        #[serde(default)]
        stream: u8,
    },
    Disconnect {
        sid: u32,
    },
    TerminalOpen {
        sid: u32,
        term: u32,
        size: TermSize,
        #[serde(default)]
        resume: Option<TerminalResume>,
    },
    TerminalInput {
        sid: u32,
        term: u32,
        data: String,
    },
    TerminalResize {
        sid: u32,
        term: u32,
        size: TermSize,
    },
    TerminalAck {
        sid: u32,
        term: u32,
        offset: u64,
    },
    TerminalClose {
        sid: u32,
        term: u32,
    },
    Reprobe { sid: u32 },
    Telemetry {
        sid: u32,
        #[serde(default)]
        telemetry: Box<ControllerFrontendDebug>,
    },
    PortMappingAdd { sid: u32, rule: PortRule },
    PortMappingRemove { sid: u32, id: String },
    PortMappingClear { sid: u32 },
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Input { sid, events } => f
                .debug_struct("Input")
                .field("sid", sid)
                .field("events", events)
                .finish(),
            Self::Settings { sid, settings } => f
                .debug_struct("Settings")
                .field("sid", sid)
                .field("settings", settings)
                .finish(),
            Self::Keyframe { sid, stream } => f
                .debug_struct("Keyframe")
                .field("sid", sid)
                .field("stream", stream)
                .finish(),
            Self::Display { sid, index } => f
                .debug_struct("Display")
                .field("sid", sid)
                .field("index", index)
                .finish(),
            Self::Application { sid, window, .. } => f
                .debug_struct("Application")
                .field("sid", sid)
                .field("window", window)
                .finish(),
            Self::View { sid, streams } => f
                .debug_struct("View")
                .field("sid", sid)
                .field("streams", streams)
                .finish(),
            Self::Audio { sid, enabled } => f
                .debug_struct("Audio")
                .field("sid", sid)
                .field("enabled", enabled)
                .finish(),
            Self::Camera { sid, .. } => f.debug_tuple("Camera").field(sid).finish(),
            Self::Annotate { sid, .. } => f.debug_tuple("Annotate").field(sid).finish(),
            Self::HostMute { sid, on } => f
                .debug_struct("HostMute")
                .field("sid", sid)
                .field("on", on)
                .finish(),
            Self::Mic { sid, enabled } => f
                .debug_struct("Mic")
                .field("sid", sid)
                .field("enabled", enabled)
                .finish(),
            Self::Privacy { sid, on } => f
                .debug_struct("Privacy")
                .field("sid", sid)
                .field("on", on)
                .finish(),
            Self::VirtualDisplay {
                sid,
                on,
                width,
                height,
                ..
            } => f
                .debug_struct("VirtualDisplay")
                .field("sid", sid)
                .field("on", on)
                .field("width", width)
                .field("height", height)
                .finish(),
            Self::UnlockPin { sid, .. } => f
                .debug_struct("UnlockPin")
                .field("sid", sid)
                .field("pin", &"[REDACTED]")
                .finish(),
            Self::Clipboard { sid, text } => f
                .debug_struct("Clipboard")
                .field("sid", sid)
                .field("text_len", &text.len())
                .finish(),
            Self::ClipboardSync { sid, enabled } => f
                .debug_struct("ClipboardSync")
                .field("sid", sid)
                .field("enabled", enabled)
                .finish(),
            Self::ClipboardCleared { sid } => f
                .debug_struct("ClipboardCleared")
                .field("sid", sid)
                .finish(),
            Self::Ack { sid, seq, stream } => f
                .debug_struct("Ack")
                .field("sid", sid)
                .field("seq", seq)
                .field("stream", stream)
                .finish(),
            Self::Disconnect { sid } => f.debug_struct("Disconnect").field("sid", sid).finish(),
            Self::TerminalOpen {
                sid,
                term,
                size,
                resume,
            } => f
                .debug_struct("TerminalOpen")
                .field("sid", sid)
                .field("term", term)
                .field("size", size)
                .field("resume", resume)
                .finish(),
            Self::TerminalInput { sid, term, data } => f
                .debug_struct("TerminalInput")
                .field("sid", sid)
                .field("term", term)
                .field("data_len", &data.len())
                .finish(),
            Self::TerminalResize { sid, term, size } => f
                .debug_struct("TerminalResize")
                .field("sid", sid)
                .field("term", term)
                .field("size", size)
                .finish(),
            Self::TerminalAck { sid, term, offset } => f
                .debug_struct("TerminalAck")
                .field("sid", sid)
                .field("term", term)
                .field("offset", offset)
                .finish(),
            Self::TerminalClose { sid, term } => f
                .debug_struct("TerminalClose")
                .field("sid", sid)
                .field("term", term)
                .finish(),
            Self::Reprobe { sid } => f.debug_struct("Reprobe").field("sid", sid).finish(),
            Self::Telemetry { sid, .. } => f
                .debug_struct("Telemetry")
                .field("sid", sid)
                .finish(),
            Self::PortMappingAdd { sid, rule } => f.debug_struct("PortMappingAdd").field("sid", sid).field("rule", rule).finish(),
            Self::PortMappingRemove { sid, id } => f.debug_struct("PortMappingRemove").field("sid", sid).field("id", id).finish(),
            Self::PortMappingClear { sid } => f.debug_struct("PortMappingClear").field("sid", sid).finish(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalResume {
    pub token: String,
    pub offset: u64,
}

pub const MAX_TERMINAL_INPUT: usize = 1 << 20;

impl Command {
    pub fn sid(&self) -> u32 {
        match self {
            Command::Input { sid, .. }
            | Command::Settings { sid, .. }
            | Command::Keyframe { sid, .. }
            | Command::Display { sid, .. }
            | Command::Application { sid, .. }
            | Command::View { sid, .. }
            | Command::Audio { sid, .. }
            | Command::Annotate { sid, .. }
            | Command::HostMute { sid, .. }
            | Command::Mic { sid, .. }
            | Command::Camera { sid, .. }
            | Command::Privacy { sid, .. }
            | Command::VirtualDisplay { sid, .. }
            | Command::UnlockPin { sid, .. }
            | Command::Clipboard { sid, .. }
            | Command::ClipboardSync { sid, .. }
            | Command::ClipboardCleared { sid }
            | Command::Ack { sid, .. }
            | Command::Disconnect { sid }
            | Command::TerminalOpen { sid, .. }
            | Command::TerminalInput { sid, .. }
            | Command::TerminalResize { sid, .. }
            | Command::TerminalAck { sid, .. }
            | Command::TerminalClose { sid, .. }
            | Command::Reprobe { sid }
            | Command::Telemetry { sid, .. }
            | Command::PortMappingAdd { sid, .. }
            | Command::PortMappingRemove { sid, .. }
            | Command::PortMappingClear { sid } => *sid,
        }
    }
}

type Pending = Arc<Mutex<HashMap<u32, oneshot::Sender<Result<SessionGrant, Problem>>>>>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectOptions {
    #[serde(default)]
    pub resume: Option<ResumeToken>,
    #[serde(default)]
    pub host_key: Option<String>,
    #[serde(default)]
    pub pairing: Option<String>,
    #[serde(default)]
    pub settings: QualitySettings,
    #[serde(default)]
    pub audio: bool,
    #[serde(default)]
    pub view: Vec<StreamView>,
    #[serde(default)]
    pub privacy: bool,
    #[serde(default)]
    pub terminal: bool,
    #[serde(default)]
    pub application: bool,
    /// 仅观看桌面：握手时确定，不能在会话中开启控制。
    #[serde(default)]
    pub view_only: bool,
    #[serde(default)]
    pub virtual_display: Option<airhand_proto::session::VirtualDisplayConfig>,
    #[serde(default)]
    pub preferred_node: Option<String>,
    #[serde(default)]
    pub native_decode: Vec<airhand_proto::session::Codec>,
}

#[derive(Clone)]
struct Live {
    conn: Connection,
    endpoint: Endpoint,
    punch: direct::Punch,
    primary_kind: crate::paths::PathKind,
    alt_direct: Option<net::DirectTransport>,
    direct_hub: Option<Arc<direct::controller::ControllerDirectHub>>,
    reflectors: Arc<Mutex<Vec<SocketAddr>>>,
    bypass_reflectors: Arc<Mutex<Vec<SocketAddr>>>,
    portmap: Arc<direct::portmap::PortMapper>,
    tun_env: crate::bypass::TunEnvironment,
    router: Arc<Router>,
    tx: mpsc::Sender<ClientMsg>,
    pending: Pending,
}

struct ControllerDebugCollector {
    name: String,
    os: String,
    version: String,
    socks5_proxy: bool,
    primary_kind: crate::paths::PathKind,
    alt_local_addr: Option<SocketAddr>,
    tun_env: crate::bypass::TunEnvironment,
    paths: crate::paths::Paths,
    direct_debug: Arc<Mutex<crate::debug::ControllerDirectState>>,
    merge_debug: Vec<crate::debug::MergeDebug>,
    stats: Arc<Mutex<session::Stats>>,
    relay_node_id: Option<String>,
    local_addr: Option<SocketAddr>,
    frontend: Mutex<Option<(ControllerFrontendDebug, Instant)>>,
}

impl ControllerDebugCollector {
    fn snapshot(&self, node_latencies: Vec<NodeLatency>) -> ControllerSessionDebug {
        let st = self.stats.lock().unwrap().snapshot();
        let direct_state = self.direct_debug.lock().unwrap().clone();
        let direct_conn = self.paths.direct();
        let direct_connected = direct_conn.is_some();
        let addr_for = |kind: crate::paths::PathKind| {
            if kind == self.primary_kind {
                self.local_addr
            } else {
                self.alt_local_addr.or(self.local_addr)
            }
        };
        let active_kind = self.paths.active_direct_kind();
        let direct_local = addr_for(active_kind.unwrap_or(self.primary_kind));
        let direct_peer_addr = direct_conn
            .as_ref()
            .map(|c| crate::debug::canonical_addr(c.remote_address()))
            .or(direct_state.direct_peer_addr);
        let direct_quic = direct_conn
            .as_ref()
            .map(|c| crate::debug::quic_stats(c, direct_local));
        let active_direct_kind = active_kind
            .map(|k| k.label().to_string())
            .or_else(|| direct_conn.is_none().then_some(direct_state.active_direct_kind).flatten());
        let alt_pair = self.paths.alt_direct();
        let (alt_direct_peer_addr, alt_direct_kind, alt_direct_quic) = match alt_pair {
            Some((c, k)) => (
                Some(crate::debug::canonical_addr(c.remote_address())),
                Some(k.label().to_string()),
                Some(crate::debug::quic_stats(&c, addr_for(k))),
            ),
            None => (None, None, None),
        };
        let relay_quic = Some(crate::debug::quic_stats(self.paths.relay(), self.local_addr));
        let media_path = if self.paths.media_is_direct() || st.direct {
            "direct".to_string()
        } else {
            "relay".to_string()
        };
        let streams = self.merge_debug.iter().map(|m| m.snapshot()).collect();
        let frontend = self.frontend.lock().unwrap().as_ref().map(|(f, at)| {
            let mut out = f.clone();
            out.reported_age_ms = Some(at.elapsed().as_millis() as u64);
            out
        });
        ControllerSessionDebug {
            name: self.name.clone(),
            os: self.os.clone(),
            version: self.version.clone(),
            uptime_secs: st.uptime_secs,
            socks5_proxy: self.socks5_proxy,
            media_path,
            observed_addr: direct_state.observed_addr,
            local_candidates: direct_state.local_candidates,
            peer_candidates: direct_state.peer_candidates,
            relay_node_id: self.relay_node_id.clone(),
            relay_quic,
            direct_connected,
            direct_peer_addr,
            direct_quic,
            nat_type: direct_state.nat_type,
            port_mapped_addr: direct_state.port_mapped_addr,
            direct_method: direct_state.direct_method,
            prflx_discovered: direct_state.prflx_discovered,
            fps: st.fps,
            kbps: st.kbps,
            app_rtt_ms: st.rtt_ms,
            app_min_rtt_ms: st.min_rtt_ms,
            app_jitter_ms: st.jitter_ms,
            stall_pct: st.stall_pct,
            width: st.width,
            height: st.height,
            total_frames: st.total_frames,
            skipped_frames: st.skipped_frames,
            streams,
            frontend,
            node_latencies,
            tun_detected: Some(self.tun_env.tun_detected),
            tun_iface: self.tun_env.tun_iface.clone(),
            physical_uplink: self.tun_env.physical.as_ref().map(|u| u.display_label()),
            tun_bypass_status: Some(self.tun_env.status.clone()),
            signaling_path_kind: Some(self.primary_kind.label().to_string()),
            active_direct_kind,
            alt_direct_peer_addr,
            alt_direct_kind,
            alt_direct_quic,
        }
    }
}

struct SessionHandle {
    camera_allowed: bool,
    session_id: u64,
    tx: queue::Sender,
    bulk: mpsc::Sender<Bytes>,
    term_in: mpsc::Sender<(u32, Bytes)>,
    term_in_bytes: Arc<AtomicUsize>,
    task: AbortHandle,
    clipboard: Option<Arc<AtomicBool>>,
    arrivals: Arc<Mutex<Vec<session::Arrivals>>>,
    feedback: Arc<session::Feedback>,
    mic: Mic,
    camera: crate::camera::Feed,
    files: Files,
    held: Arc<Mutex<Option<VecDeque<ControllerMsg>>>>,
    remote: Arc<Mutex<Option<RemoteOffer>>>,
    debug: Arc<ControllerDebugCollector>,
    port_forward: Option<Arc<PortForwardController>>,
}

struct Mic {
    tx: mpsc::Sender<Bytes>,
    on: AtomicBool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceStatusUpdate {
    pub device_id: String,
    pub code: u32,
    pub online: bool,
    pub name: String,
    pub os: String,
}

pub type DeviceStatusHandler = Arc<dyn Fn(DeviceStatusUpdate) + Send + Sync + 'static>;
pub type ServerMetaHandler =
    Arc<dyn Fn(Option<String>, Option<airhand_proto::signal::AccountInfo>) + Send + Sync + 'static>;

impl ControllerService {
    pub fn set_device_status_handler(&self, handler: DeviceStatusHandler) {
        *self.inner.device_status.lock().unwrap() = Some(handler);
    }

    pub fn set_meta_handler(&self, handler: ServerMetaHandler) {
        let api_url = self.inner.api_url.lock().unwrap().clone();
        let account = self.inner.account.lock().unwrap().clone();
        *self.inner.server_meta.lock().unwrap() = Some(Arc::clone(&handler));
        if api_url.is_some() || account.is_some() {
            handler(api_url, account);
        }
    }
}

struct Inner {
    cfg: Arc<LinkConfig>,
    identity: Identity,
    rt: Handle,
    auth_token: Mutex<Option<String>>,
    auth_watch: watch::Sender<Option<String>>,
    api_url: Mutex<Option<String>>,
    account: Mutex<Option<airhand_proto::signal::AccountInfo>>,
    device_status: Mutex<Option<DeviceStatusHandler>>,
    server_meta: Mutex<Option<ServerMetaHandler>>,
    live: Mutex<Option<Live>>,
    sessions: Mutex<HashMap<u32, SessionHandle>>,
    last_latencies: Mutex<Vec<NodeLatency>>,
    next_req: AtomicU32,
    next_sid: AtomicU32,
    host_online: HostOnline,
}

pub struct ControllerService {
    inner: Arc<Inner>,
    task: JoinHandle<()>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub sid: u32,
    pub code: String,
    pub host_name: String,
    pub host_os: String,
    pub resume: ResumeToken,
    pub host_key: String,
    pub safety: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guest_throttled: bool,
}

impl ControllerService {
    pub fn start(
        cfg: Arc<LinkConfig>,
        rt: Handle,
        report: Report,
        host_online: HostOnline,
        identity: Identity,
    ) -> Self {
        let auth_token = cfg.auth_token.clone();
        let (auth_watch, _) = watch::channel(auth_token.clone());
        let inner = Arc::new(Inner {
            cfg,
            identity,
            rt: rt.clone(),
            auth_token: Mutex::new(auth_token),
            auth_watch,
            api_url: Mutex::new(None),
            account: Mutex::new(None),
            device_status: Mutex::default(),
            server_meta: Mutex::default(),
            live: Mutex::default(),
            sessions: Mutex::default(),
            last_latencies: Mutex::default(),
            next_req: AtomicU32::new(0),
            next_sid: AtomicU32::new(0),
            host_online,
        });
        let task = rt.spawn(run(inner.clone(), report));
        Self { inner, task }
    }

    pub fn api_url(&self) -> Option<String> {
        self.inner.api_url.lock().unwrap().clone()
    }

    pub fn account(&self) -> Option<airhand_proto::signal::AccountInfo> {
        self.inner.account.lock().unwrap().clone()
    }

    pub fn set_auth_token(&self, token: Option<String>) {
        *self.inner.auth_token.lock().unwrap() = token.clone();
        if token.is_none() {
            *self.inner.account.lock().unwrap() = None;
        }
        let _ = self.inner.auth_watch.send(token);
    }

    pub fn has_session(&self, sid: u32) -> bool {
        self.inner.sessions.lock().unwrap().contains_key(&sid)
    }

    pub async fn connect(
        &self,
        code: &str,
        opts: ConnectOptions,
        ui: Arc<dyn SessionUi>,
        frontend: Frontend,
    ) -> Result<SessionInfo, Problem> {
        let code = airhand_proto::parse_code(code).ok_or(Problem::InvalidCode)?;
        let pairing = match opts.pairing.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(p) => Some(airhand_proto::parse_pairing(p).ok_or(Problem::PairingFailed)?),
        };
        let host_key = match opts.host_key.as_deref() {
            None | Some("") => None,
            Some(k) => {
                Some(secure::unhex32(k).ok_or_else(|| Problem::failed("invalid saved host key"))?)
            }
        };
        let mut intro = secure::controller_intro(
            &self.inner.cfg.name,
            &self.inner.cfg.os,
            opts.settings,
            opts.audio && !opts.application,
            opts.view,
            opts.privacy && !opts.view_only && !opts.application,
        );
        use airhand_proto::handshake::SessionMode;
        intro.mode = match (opts.terminal, opts.view_only, opts.application) {
            (false, false, false) => SessionMode::Desktop,
            (true, false, false) => SessionMode::Terminal,
            (false, true, false) => SessionMode::ViewOnly,
            (false, false, true) => SessionMode::Application,
            _ => return Err(Problem::failed("conflicting session modes")),
        };
        intro.virtual_display = if opts.view_only || opts.application {
            None
        } else {
            opts.virtual_display.map(|v| v.sanitized())
        };
        let (live, grant, link) = self
            .open_link(
                code,
                host_key,
                pairing.as_deref(),
                opts.resume,
                opts.preferred_node,
                &intro,
            )
            .await?;
        self.start_session(
            code,
            live,
            grant,
            link,
            ui,
            frontend,
            matches!(intro.mode, SessionMode::Desktop),
        )
    }

    /// 只连已配对或同账号绑定的设备一次。不建可重连的会话，不接入剪贴板；断线时不能推断成功，也不能重发。
    pub async fn device_action(
        &self,
        code: &str,
        host_key: &str,
        resume: Option<ResumeToken>,
        action: DeviceAction,
    ) -> Result<DeviceActionStatus, Problem> {
        let code = airhand_proto::parse_code(code).ok_or(Problem::InvalidCode)?;
        let key = secure::unhex32(host_key).ok_or(Problem::PairingRequired)?;
        let mut intro = secure::controller_intro(
            &self.inner.cfg.name,
            &self.inner.cfg.os,
            QualitySettings::default(),
            false,
            Vec::new(),
            false,
        );
        intro.mode = SessionMode::DeviceAction(action);
        tokio::time::timeout(Duration::from_secs(20), async {
            let (_, _, mut link) = self
                .open_link(code, Some(key), None, resume, None, &intro)
                .await?;
            match link.receiver.recv().await {
                Ok(FromHost::Control(HostMsg::DeviceAction(status))) => Ok(status),
                Ok(FromHost::Control(HostMsg::Bye(reason))) => Err(reason.into()),
                _ => Err(Problem::HostEnded),
            }
        })
        .await
        .unwrap_or(Err(Problem::HostUnresponsive))
    }

    /// 普通会话和一次性设备操作使用相同的中转授权、公钥校验和端到端握手。
    async fn open_link(
        &self,
        code: u32,
        host_key: Option<PublicKey>,
        pairing: Option<&str>,
        resume: Option<ResumeToken>,
        preferred_node: Option<String>,
        intro: &ControllerIntro,
    ) -> Result<(Live, SessionGrant, Established), Problem> {
        let (initiator, init) = secure::initiate(InitiatorParams {
            code,
            me: &self.inner.identity,
            host_key,
            pairing,
            intro,
        })
        .map_err(Problem::failed)?;
        let live = self
            .inner
            .live
            .lock()
            .unwrap()
            .clone()
            .ok_or(Problem::NotConnected)?;
        let req_id = self.inner.next_req.fetch_add(1, Ordering::Relaxed);
        let (otx, orx) = oneshot::channel();
        {
            let mut pending = live.pending.lock().unwrap();
            if pending.len() >= 64 {
                return Err(Problem::failed("too many pending connections"));
            }
            pending.insert(req_id, otx);
        }
        struct RequestGuard(Pending, u32);
        impl Drop for RequestGuard {
            fn drop(&mut self) {
                self.0.lock().unwrap().remove(&self.1);
            }
        }
        let _request = RequestGuard(live.pending.clone(), req_id);
        live.tx
            .try_send(ClientMsg::Connect {
                req_id,
                code,
                resume,
                init,
                preferred_node,
            })
            .map_err(|_| server_gone())?;
        let grant = match tokio::time::timeout(Duration::from_secs(10), orx).await {
            Ok(Ok(Ok(g))) => g,
            Ok(Ok(Err(e))) => return Err(e),
            Ok(Err(_)) => return Err(server_gone()),
            Err(_) => {
                live.pending.lock().unwrap().remove(&req_id);
                return Err(Problem::ServerTimeout);
            }
        };

        let uplink = (live.primary_kind == crate::paths::PathKind::PhysicalBypass)
            .then_some(live.tun_env.physical.as_ref())
            .flatten();
        let link = establish_with_relays_uplink(
            &live.endpoint,
            &live.router,
            &live.conn,
            grant.session_id,
            &grant.relays,
            uplink,
            initiator,
        )
        .await
        .map_err(|e| Problem::from_error(e, Problem::failed))?;
        Ok((live, grant, link))
    }

    fn start_session(
        &self,
        code: u32,
        live: Live,
        grant: SessionGrant,
        link: Established,
        ui: Arc<dyn SessionUi>,
        frontend: Frontend,
        camera_allowed: bool,
    ) -> Result<SessionInfo, Problem> {
        let (peer, safety) = (link.peer, link.safety.clone());
        let arrivals = Arc::new(Mutex::new(session::arrivals()));

        let sid = self.inner.next_sid.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = queue::channel();
        let (bulk_tx, bulk_rx) = mpsc::channel(BULK_QUEUE);
        let (mic_tx, mic_rx) = mpsc::channel(MIC_QUEUE);
        let camera = crate::camera::Feed::new();
        let mic = Mic {
            tx: mic_tx,
            on: AtomicBool::new(false),
        };
        let (file_keys, file_streams) = link.files;
        let port_forward = if !camera_allowed {
            None
        } else {
            Some(PortForwardController::start(grant.session_id, link.paths.clone(), link.port_forward, link.port_forward_keys))
        };
        let (files, files_task) = Files::start(
            grant.session_id,
            link.paths.clone(),
            file_keys,
            grant.file_limit,
            ControllerPeer(Mutex::new(Some((tx.clone(), bulk_tx.clone())))),
            file_streams,
        );
        let remote: Arc<Mutex<Option<RemoteOffer>>> = Arc::default();
        let feedback = Arc::new(session::Feedback::new(link.datagrams));
        let (offers_tx, mut offers) = mpsc::channel(4);
        let answer = tx.clone();
        let direct_debug = Arc::new(Mutex::new(crate::debug::ControllerDirectState {
            observed_addr: Some(crate::debug::canonical_addr(grant.observed)),
            ..Default::default()
        }));
        let direct: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> =
            if self.inner.cfg.socks5_proxy.is_some() {
                Box::pin(async move {
                    while offers.recv().await.is_some() {}
                })
            } else {
                Box::pin(direct::controller::run(direct::controller::Session {
                    endpoint: live.endpoint.clone(),
                    punch: live.punch.clone(),
                    primary_kind: live.primary_kind,
                    alt: live.alt_direct.clone(),
                    hub: live.direct_hub.clone(),
                    reflectors: live.reflectors.clone(),
                    bypass_reflectors: live.bypass_reflectors.clone(),
                    portmap: live.portmap.clone(),
                    session_id: grant.session_id,
                    peer_key: peer,
                    direct_hints: self.inner.cfg.direct_hints.clone(),
                    observed: grant.observed,
                    paths: link.paths.clone(),
                    feed: link.feed,
                    offers,
                    answer: Box::new(move |offer| {
                        let _ = answer.send(ControllerMsg::Direct(offer));
                    }),
                    debug: direct_debug.clone(),
                }))
            };
        let (mode, clipboard) = match frontend {
            Frontend::Desktop { clipboard, sync } => {
                if camera_allowed && ui.file_panel() && let Some(disk) = clipboard.local_disk() {
                    files.mount_disk(disk, false);
                }
                let sync = sync && !ui.file_panel();
                let enabled = Arc::new(AtomicBool::new(sync));
                let mode = session::Mode::Desktop {
                    clip: Arc::new(Mutex::new(clipboard)),
                    enabled: enabled.clone(),
                };
                (mode, Some(enabled))
            }
            Frontend::Browser => (session::Mode::Browser, None),
        };
        let merge_debug = link.receiver.merge_debug();
        let local_addr = live.endpoint.local_addr().ok();
        let alt_local_addr = live
            .alt_direct
            .as_ref()
            .and_then(|a| a.endpoint.local_addr().ok());
        let relay_node_id = link.relay_node_id.clone();
        let stats = Arc::new(Mutex::new(session::Stats::default()));
        let debug = Arc::new(ControllerDebugCollector {
            name: self.inner.cfg.name.clone(),
            os: self.inner.cfg.os.clone(),
            version: self
                .inner
                .cfg
                .app_version
                .clone()
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string()),
            socks5_proxy: self.inner.cfg.socks5_proxy.is_some(),
            primary_kind: live.primary_kind,
            alt_local_addr,
            tun_env: live.tun_env.clone(),
            paths: link.paths.clone(),
            direct_debug,
            merge_debug,
            stats: stats.clone(),
            relay_node_id,
            local_addr,
            frontend: Mutex::default(),
        });
        let (term_in_tx, term_in_rx) = mpsc::channel(TERM_IN_QUEUE);
        let term_in_bytes = Arc::new(AtomicUsize::new(0));
        let io = session::SessionIo {
            control: link.control,
            bulk: (link.bulk.0, bulk_rx, link.bulk.1),
            bulk_tx: bulk_tx.clone(),
            recv: link.receiver,
            ui,
            mode,
            arrivals: arrivals.clone(),
            feedback: feedback.clone(),
            paths: link.paths,
            direct: session::Direct {
                offers: offers_tx,
                task: direct,
            },
            mic: (grant.session_id, mic_rx, link.mic),
            camera: (camera.clone(), link.camera),
            files: (files.clone(), files_task),
            remote: remote.clone(),
            stats,
            term_in: (term_in_rx, term_in_bytes.clone()),
        };
        let registration = link.registration;
        let relay_guard = link.relay_guard;
        let inner = self.inner.clone();
        let tx2 = tx.clone();
        let mut sessions = self.inner.sessions.lock().unwrap();
        let handle = self.inner.rt.spawn(async move {
            let _registration = registration;
            let _relay_guard = relay_guard;
            session::run(sid, io, tx2, rx).await;
            inner.sessions.lock().unwrap().remove(&sid);
        });
        sessions.insert(
            sid,
            SessionHandle {
                camera_allowed,
                session_id: grant.session_id,
                tx,
                bulk: bulk_tx,
                term_in: term_in_tx,
                term_in_bytes,
                task: handle.abort_handle(),
                clipboard,
                arrivals,
                feedback,
                mic,
                camera,
                files,
                held: Arc::default(),
                remote,
                debug,
                port_forward,
            },
        );
        info!(sid, code, host = %grant.host_name, %safety, guest_throttled = grant.guest_throttled, "session established");
        Ok(SessionInfo {
            sid,
            code: airhand_proto::format_code(code),
            host_name: grant.host_name,
            host_os: grant.host_os,
            resume: grant.resume,
            host_key: secure::hex(&peer),
            safety,
            guest_throttled: grant.guest_throttled,
        })
    }

    pub fn command(&self, cmd: Command) -> Result<(), Problem> {
        let msg = match cmd {
            Command::Input { sid, events } => return self.input(sid, queue::input(events)),
            Command::Settings { sid, settings } => {
                (sid, ControllerMsg::Settings(settings.sanitized()))
            }
            Command::Keyframe { sid, stream } => {
                let sessions = self.inner.sessions.lock().unwrap();
                let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
                let Some(after) = s
                    .arrivals
                    .lock()
                    .unwrap()
                    .get(stream as usize)
                    .map(|a| a.last())
                else {
                    return Ok(());
                };
                return s.tx.send(ControllerMsg::RequestKeyframe { after, stream });
            }
            Command::Display { sid, index } => (
                sid,
                ControllerMsg::View {
                    streams: vec![StreamView::display(index)],
                },
            ),
            Command::Application { sid, window, size } => {
                (sid, ControllerMsg::Application { id: window, size })
            }
            Command::View { sid, mut streams } => {
                streams.truncate(airhand_proto::MAX_STREAMS as usize);
                (sid, ControllerMsg::View { streams })
            }
            Command::Audio { sid, enabled } => (sid, ControllerMsg::Audio { enabled }),
            Command::Privacy { sid, on } => (sid, ControllerMsg::Privacy { on }),
            Command::Annotate { sid, generation, action } => {
                if generation == 0 || !action.valid() { return Ok(()); }
                (sid, ControllerMsg::Annotate { generation, action })
            }
            Command::HostMute { sid, on } => (sid, ControllerMsg::HostMute { on }),
            Command::VirtualDisplay {
                sid,
                on,
                width,
                height,
                scale,
                position,
            } => (sid, ControllerMsg::VirtualDisplay { on, width, height, scale, position }),
            Command::UnlockPin { sid, pin } => {
                if !airhand_proto::session::valid_unlock_pin(&pin) {
                    warn!(sid, len = pin.len(), "ignoring an invalid unlock PIN");
                    return Ok(());
                }
                (sid, ControllerMsg::UnlockPin { pin })
            }
            Command::Mic { sid, enabled } => {
                let sessions = self.inner.sessions.lock().unwrap();
                let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
                s.mic.on.store(enabled, Ordering::Relaxed);
                return s.tx.send(ControllerMsg::Mic { enabled });
            }
            Command::Camera { sid, generation } => {
                let sessions = self.inner.sessions.lock().unwrap();
                let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
                if !s.camera_allowed {
                    return Ok(());
                }
                s.camera.request(generation);
                return s.tx.send(ControllerMsg::Camera { generation });
            }
            Command::Clipboard { sid, text } => {
                let sessions = self.inner.sessions.lock().unwrap();
                let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
                s.files.withdraw();
                send_clipboard(&s.bulk, text);
                return Ok(());
            }
            Command::ClipboardSync { sid, enabled } => {
                let sessions = self.inner.sessions.lock().unwrap();
                let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
                if let Some(c) = &s.clipboard {
                    c.store(enabled, Ordering::Relaxed);
                    if !enabled {
                        // 不让正在取回的图片在关闭同步之后才写进本机剪贴板。
                        s.files.remote_cleared();
                    }
                }
                return Ok(());
            }
            Command::ClipboardCleared { sid } => {
                let sessions = self.inner.sessions.lock().unwrap();
                let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
                s.files.withdraw();
                return Ok(());
            }
            Command::Ack { sid, seq, stream } => return self.ack(sid, stream, seq),
            Command::Disconnect { sid } => {
                self.disconnect(sid);
                return Ok(());
            }
            Command::TerminalOpen {
                sid,
                term: id,
                size,
                resume,
            } => {
                let resume = match resume {
                    None => None,
                    Some(r) => Some(Resume {
                        token: secure::unhex(&r.token)
                            .ok_or_else(|| Problem::failed("invalid terminal token"))?,
                        offset: r.offset,
                    }),
                };
                let size = size.sanitized();
                (sid, terminal(TermRequest::Open { id, size, resume }))
            }
            Command::TerminalInput {
                sid,
                term: id,
                data,
            } => {
                if data.len() > MAX_TERMINAL_INPUT {
                    return Err(Problem::failed("the terminal input is too large"));
                }
                let sessions = self.inner.sessions.lock().unwrap();
                let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
                let len = data.len();
                let mut cur = s.term_in_bytes.load(Ordering::Relaxed);
                loop {
                    let next = cur
                        .checked_add(len)
                        .ok_or_else(|| Problem::failed("too much terminal input queued"))?;
                    if next > MAX_QUEUED_TERM_BYTES {
                        return Err(Problem::failed("too much terminal input queued"));
                    }
                    match s.term_in_bytes.compare_exchange_weak(
                        cur,
                        next,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    ) {
                        Ok(_) => break,
                        Err(observed) => cur = observed,
                    }
                }
                match s.term_in.try_send((id, Bytes::from(data))) {
                    Ok(()) => return Ok(()),
                    Err(e) => {
                        let _ = s
                            .term_in_bytes
                            .try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                                Some(cur.saturating_sub(len))
                            });
                        return Err(match e {
                            mpsc::error::TrySendError::Closed(_) => Problem::SessionEnded,
                            mpsc::error::TrySendError::Full(_) => {
                                Problem::failed("too much terminal input queued")
                            }
                        });
                    }
                }
            }
            Command::TerminalResize {
                sid,
                term: id,
                size,
            } => {
                let size = size.sanitized();
                (sid, terminal(TermRequest::Resize { id, size }))
            }
            Command::TerminalAck {
                sid,
                term: id,
                offset,
            } => (sid, terminal(TermRequest::Ack { id, offset })),
            Command::TerminalClose { sid, term: id } => (sid, terminal(TermRequest::Close { id })),
            // Round zero is never negotiated. Older hosts ignore it as a stale answer.
            Command::Reprobe { sid } => (sid, ControllerMsg::Direct(airhand_proto::session::DirectOffer {
                round: 0, addrs: Vec::new(), cert: [0; 32], nat: Default::default(),
            })),
            Command::Telemetry { sid, telemetry } => {
                let sessions = self.inner.sessions.lock().unwrap();
                if let Some(s) = sessions.get(&sid) {
                    *s.debug.frontend.lock().unwrap() = Some((*telemetry, Instant::now()));
                }
                return Ok(());
            }
            Command::PortMappingAdd { sid, rule } => {
                let sessions = self.inner.sessions.lock().unwrap();
                let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
                s.port_forward.as_ref().ok_or_else(|| Problem::failed("port mapping is not available in this session"))?
                    .add(rule).map_err(Problem::failed)?;
                return Ok(());
            }
            Command::PortMappingRemove { sid, id } => {
                let sessions = self.inner.sessions.lock().unwrap();
                let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
                if let Some(port_forward) = &s.port_forward { port_forward.remove(&id); }
                return Ok(());
            }
            Command::PortMappingClear { sid } => {
                let sessions = self.inner.sessions.lock().unwrap();
                let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
                if let Some(port_forward) = &s.port_forward { port_forward.close_all(); }
                return Ok(());
            }
        };
        self.send(msg.0, msg.1)
    }

    fn send(&self, sid: u32, msg: ControllerMsg) -> Result<(), Problem> {
        let sessions = self.inner.sessions.lock().unwrap();
        let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
        s.tx.send(msg)
    }

    fn input(&self, sid: u32, msg: ControllerMsg) -> Result<(), Problem> {
        let sessions = self.inner.sessions.lock().unwrap();
        let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
        let mut held = s.held.lock().unwrap();
        if let Some(q) = held.as_mut() {
            if q.len() >= MAX_HELD_INPUT {
                q.clear();
                q.push_back(queue::input(vec![InputEvent::ReleaseAll]));
            }
            q.push_back(msg);
            return Ok(());
        }
        if !s.files.awaiting_ready() {
            drop(held);
            return s.tx.send(msg);
        }
        *held = Some(VecDeque::from([msg]));
        let (files, held, tx) = (s.files.clone(), s.held.clone(), s.tx.clone());
        self.inner.rt.spawn(async move {
            if !files.await_ready(HOLD_INPUT).await {
                debug!(
                    "the host didn't confirm the clipboard files in time, sending the input anyway"
                );
            }
            loop {
                let next = {
                    let mut held = held.lock().unwrap();
                    match held.as_mut().and_then(VecDeque::pop_front) {
                        Some(m) => m,
                        None => {
                            *held = None;
                            break;
                        }
                    }
                };
                if tx.send(next).is_err() {
                    held.lock().unwrap().take();
                    break;
                }
            }
        });
        Ok(())
    }

    pub fn session_files(&self, sid: u32) -> Result<Files, Problem> {
        let sessions = self.inner.sessions.lock().unwrap();
        Ok(sessions.get(&sid).ok_or(Problem::NoSession)?.files.clone())
    }

    #[cfg(feature = "console")]
    pub(crate) fn forward_clipboard(&self, source: u32, sid: u32, clip: u32) -> Result<(), Problem> {
        let copy = self.remote_files(source, clip)?;
        if source == sid || !copy.is_current() || copy.is_image() {
            return Err(Problem::failed("clipboard source expired"));
        }
        let (files, enabled) = {
            let sessions = self.inner.sessions.lock().unwrap();
            let allow = |id| sessions.get(&id).filter(|s| s.camera_allowed)
                .and_then(|s| s.clipboard.clone()).filter(|flag| flag.load(std::sync::atomic::Ordering::Relaxed))
                .ok_or_else(|| Problem::failed("clipboard disabled"));
            let enabled = [allow(source)?, allow(sid)?];
            (sessions[&sid].files.clone(), enabled)
        };
        files.offer(Arc::new(crate::files::forward::ClipboardCopy { source: copy, enabled }))
            .map(|_| ()).ok_or_else(|| Problem::failed("file offer unavailable"))
    }

    pub fn offer_files(&self, sid: u32, provider: Arc<dyn Provider>) -> Result<(), Problem> {
        let sessions = self.inner.sessions.lock().unwrap();
        let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
        s.files
            .offer(provider)
            .map(|_| ())
            .ok_or_else(|| Problem::failed("empty file offer"))
    }

    pub fn remote_files(&self, sid: u32, clip: u32) -> Result<RemoteOffer, Problem> {
        let sessions = self.inner.sessions.lock().unwrap();
        let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
        let offer = s.remote.lock().unwrap().clone();
        offer
            .filter(|o| o.clip() == clip)
            .ok_or_else(|| Problem::failed("these clipboard files are no longer available"))
    }

    pub fn ack(&self, sid: u32, stream: u8, seq: u32) -> Result<(), Problem> {
        let sessions = self.inner.sessions.lock().unwrap();
        let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
        let arrived = s
            .arrivals
            .lock()
            .unwrap()
            .get_mut(stream as usize)
            .and_then(|a| a.take(seq));
        let Some(arrived) = arrived else {
            debug!(
                sid,
                stream, seq, "ignoring an acknowledgement for an unknown frame"
            );
            return Ok(());
        };
        s.feedback.ack(stream, seq, arrived);
        Ok(())
    }

    /// 不允许持有旧会话或旧开关代号的采集回调继续送图。
    pub fn camera(&self, sid: u32, generation: u32, jpeg: Bytes) {
        if let Some(s) = self.inner.sessions.lock().unwrap().get(&sid)
            && s.camera_allowed
        {
            s.camera.push(generation, jpeg);
        }
    }

    pub fn mic(&self, sid: u32, packet: Bytes) -> Result<(), Problem> {
        let sessions = self.inner.sessions.lock().unwrap();
        let s = sessions.get(&sid).ok_or(Problem::NoSession)?;
        if !s.mic.on.load(Ordering::Relaxed) {
            return Ok(());
        }
        if packet.len() > media::MAX_AUDIO_PACKET || media::AudioHeader::decode(&packet).is_none() {
            debug!(
                sid,
                len = packet.len(),
                "ignoring a malformed microphone packet"
            );
            return Ok(());
        }
        if let Err(mpsc::error::TrySendError::Full(_)) = s.mic.tx.try_send(packet) {
            debug!(sid, "the microphone queue is full, dropping a packet");
        }
        Ok(())
    }

    pub fn disconnect(&self, sid: u32) {
        if let Some(s) = self.inner.sessions.lock().unwrap().remove(&sid) {
            s.mic.on.store(false, Ordering::Relaxed);
            s.held.lock().unwrap().take();
            s.files.close();
            s.tx.disconnect_with_release_all();
            let task = s.task;
            self.inner.rt.spawn(async move {
                tokio::time::sleep(Duration::from_millis(150)).await;
                task.abort();
            });
        }
    }
}

fn send_clipboard(bulk: &mpsc::Sender<Bytes>, text: String) {
    if text.is_empty() || text.len() > MAX_CLIPBOARD_TEXT {
        return;
    }
    let msg = framing::encode_with_spare(&ControllerMsg::Clipboard { text }, SEAL_OVERHEAD);
    if let Err(mpsc::error::TrySendError::Full(_)) = bulk.try_send(Bytes::from(msg)) {
        warn!("the clipboard lane is busy (slow network), dropped this clipboard update");
    }
}

fn terminal(r: TermRequest) -> ControllerMsg {
    ControllerMsg::Terminal(Some(r))
}

fn server_gone() -> Problem {
    Problem::ServerLost {
        detail: "the connection closed while waiting for the answer".into(),
    }
}

impl Drop for ControllerService {
    fn drop(&mut self) {
        for (_, s) in self.inner.sessions.lock().unwrap().drain() {
            s.mic.on.store(false, Ordering::Relaxed);
            s.held.lock().unwrap().take();
            s.files.close();
            s.tx.disconnect_with_release_all();
            s.task.abort();
        }
        self.task.abort();
    }
}

async fn run(inner: Arc<Inner>, report: Report) {
    let mut reconnect = Reconnect::new(report.clone());
    loop {
        reconnect.begin();
        let result = connect_once(&inner, &report)
            .await
            .and_then(|()| Err(anyhow!("the server closed the control stream")));
        let live = inner.live.lock().unwrap().take();
        *inner.account.lock().unwrap() = None;
        if let Some(live) = live {
            live.pending.lock().unwrap().clear();
        }
        reconnect.end("controller", result).await;
    }
}

struct SignalConnGuard(Connection);

impl Drop for SignalConnGuard {
    fn drop(&mut self) {
        self.0
            .close(quinn::VarInt::from_u32(0), b"controller closed");
    }
}

async fn connect_once(inner: &Arc<Inner>, report: &Report) -> Result<()> {
    let mut cfg = (*inner.cfg).clone();
    let mut auth_rx = inner.auth_watch.subscribe();
    cfg.auth_token = auth_rx.borrow_and_update().clone();
    let sig = net::connect_signal(&cfg, Role::Controller, None).await?;
    let _sig_guard = SignalConnGuard(sig.conn.clone());
    *inner.api_url.lock().unwrap() = sig.api_url.clone();
    *inner.account.lock().unwrap() = sig.account.clone();
    if let Some(cb) = inner.server_meta.lock().unwrap().clone() {
        cb(sig.api_url.clone(), sig.account.clone());
    }
    let (tx, mut rx) = mpsc::channel::<ClientMsg>(64);
    let pending: Pending = Arc::default();
    let (router, _router): (_, OwnedTask<()>) = Router::start(&sig.conn);
    let allow_probe = cfg.socks5_proxy.is_none();
    let reflectors = Arc::new(Mutex::new(sig.server_addrs.clone()));
    let bypass_reflectors = Arc::new(Mutex::new(sig.bypass_server_addrs.clone()));
    let (pm_ep, pm_punch) = match (&sig.alt_direct, sig.primary_kind) {
        (Some(a), _) if a.kind == crate::paths::PathKind::PhysicalBypass => (&a.endpoint, &a.punch),
        _ => (&sig.endpoint, &sig.punch),
    };
    let portmap = if allow_probe && pm_punch.is_active() {
        match pm_ep.local_addr() {
            Ok(local) if local.port() != 0 => direct::portmap::PortMapper::start_with_uplink(
                local.port(),
                pm_punch.uplink().cloned(),
            ),
            _ => direct::portmap::PortMapper::disabled(),
        }
    } else {
        direct::portmap::PortMapper::disabled()
    };
    let (direct_hub, _direct_hub_task) = if allow_probe {
        match direct::controller::ControllerDirectHub::start(
            &sig.endpoint,
            sig.primary_kind,
            sig.alt_direct.as_ref(),
        ) {
            Ok((h, t)) => (Some(h), Some(t)),
            Err(e) => {
                warn!("controller direct hub unavailable: {e:#}");
                (None, None)
            }
        }
    } else {
        (None, None)
    };
    *inner.live.lock().unwrap() = Some(Live {
        conn: sig.conn.clone(),
        endpoint: sig.endpoint.clone(),
        punch: sig.punch.clone(),
        primary_kind: sig.primary_kind,
        alt_direct: sig.alt_direct.clone(),
        direct_hub,
        reflectors: reflectors.clone(),
        bypass_reflectors: bypass_reflectors.clone(),
        portmap,
        tun_env: sig.tun_env.clone(),
        router,
        tx: tx.clone(),
        pending: pending.clone(),
    });
    report(ServerState::Connected);
    info!("controller connected to the server");

    let (probe_tx, mut probe_rx) = mpsc::channel::<Vec<RelayNodeSummary>>(4);
    let tx_probe = tx.clone();
    let inner_probe = inner.clone();
    let probe_refl = reflectors;
    let probe_bypass_refl = bypass_reflectors;
    let base_addrs = sig.server_addrs;
    let bypass_base_addrs = sig.bypass_server_addrs;
    let physical_uplink = sig.tun_env.physical.clone();
    let _probe_task = OwnedTask(tokio::spawn(async move {
        if !allow_probe {
            while probe_rx.recv().await.is_some() {}
            return;
        }
        let mut nodes = Vec::new();
        let mut interval = tokio::time::interval(Duration::from_secs(300));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                msg = probe_rx.recv() => {
                    let Some(next) = msg else { break };
                    nodes = next;
                    let refls = crate::probe::resolve_reflectors(&base_addrs, &nodes).await;
                    *probe_refl.lock().unwrap() = refls;
                    if let Some(ref up) = physical_uplink {
                        let bypass_refls = crate::probe::resolve_reflectors_with_uplink(
                            &bypass_base_addrs,
                            &nodes,
                            Some(up),
                        )
                        .await;
                        *probe_bypass_refl.lock().unwrap() = bypass_refls;
                    }
                }
                _ = interval.tick() => {
                    if nodes.is_empty() {
                        continue;
                    }
                }
            }
            if !nodes.is_empty() {
                let latencies =
                    crate::probe::probe_nodes_with_uplink(&nodes, physical_uplink.as_ref()).await;
                if !latencies.is_empty() {
                    *inner_probe.last_latencies.lock().unwrap() = latencies.clone();
                    let _ = tx_probe.try_send(ClientMsg::ReportLatency { latencies });
                }
            }
        }
    }));
    if allow_probe && !sig.relay_nodes.is_empty() {
        let _ = probe_tx.try_send(sig.relay_nodes);
    }

    let mut send = sig.send;
    let mut recv = sig.recv;
    let inner = inner.clone();
    let tx_debug = tx.clone();
    let writer = async move {
        loop {
            let m = tokio::select! {
                biased;
                changed = auth_rx.changed() => match changed {
                    Ok(()) => ClientMsg::Authenticate {
                        token: auth_rx.borrow_and_update().clone(),
                    },
                    Err(_) => break,
                },
                m = rx.recv() => match m {
                    Some(m) => m,
                    None => break,
                },
            };
            tokio::time::timeout(Duration::from_secs(10), write_msg(&mut send, &m))
                .await
                .map_err(|_| anyhow!("writing to the server timed out"))??;
        }
        anyhow::Ok(())
    };
    let reader = async move {
        let mut buf = Vec::new();
        while let Some(m) = read_msg::<_, ServerMsg>(&mut recv, MAX_SIGNAL_MSG, &mut buf).await? {
            match m {
                ServerMsg::ConnectResult { req_id, outcome } => {
                    if let Some(tx) = pending.lock().unwrap().remove(&req_id) {
                        let _ = tx.send(outcome.into_result().map_err(Problem::from));
                    }
                }
                ServerMsg::HostOnline { code } => {
                    info!(code, "a host we were waiting for is back");
                    (inner.host_online)(code);
                }
                ServerMsg::RelayNodes { nodes } => {
                    let _ = probe_tx.try_send(nodes);
                }
                ServerMsg::AuthResult { account } => {
                    *inner.account.lock().unwrap() = account.clone();
                    let api_url = inner.api_url.lock().unwrap().clone();
                    if let Some(cb) = inner.server_meta.lock().unwrap().clone() {
                        cb(api_url, account);
                    }
                }
                ServerMsg::DeviceStatus {
                    device_id,
                    code,
                    online,
                    name,
                    os,
                } => {
                    if let Some(cb) = inner.device_status.lock().unwrap().clone() {
                        cb(DeviceStatusUpdate {
                            device_id,
                            code,
                            online,
                            name,
                            os,
                        });
                    }
                }
                ServerMsg::SessionDebugRequest { req_id, session_id } => {
                    let collector = {
                        let sessions = inner.sessions.lock().unwrap();
                        sessions
                            .values()
                            .find(|h| h.session_id == session_id)
                            .map(|h| h.debug.clone())
                    };
                    let envelope = match collector {
                        Some(c) => {
                            let latencies = inner.last_latencies.lock().unwrap().clone();
                            PeerDebugEnvelope {
                                found: true,
                                host: None,
                                controller: Some(c.snapshot(latencies)),
                                error: None,
                            }
                        }
                        None => PeerDebugEnvelope {
                            found: false,
                            host: None,
                            controller: None,
                            error: Some("session not active on controller".into()),
                        },
                    };
                    let payload_json = serde_json::to_string(&envelope).unwrap_or_default();
                    let _ = tx_debug
                        .send(ClientMsg::SessionDebugReport {
                            req_id,
                            session_id,
                            payload_json,
                        })
                        .await;
                }
                ServerMsg::DeviceUnbound { .. } => {}
                other => warn!("ignoring server message: {other:?}"),
            }
        }
        anyhow::Ok(())
    };
    tokio::select! {
        r = reader => r,
        r = writer => r,
        e = sig.conn.closed() => Err(anyhow!(e)),
    }
}
