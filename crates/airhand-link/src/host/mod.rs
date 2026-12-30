mod clock;
mod cursor;
pub mod pairing;
pub mod queue;
pub mod session;
mod streams;
pub mod terminal;
mod wake;
mod write;

use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airhand_proto::MAX_SIGNAL_MSG;
use airhand_proto::Role;
use airhand_proto::debug::{HostSessionDebug, PeerDebugEnvelope};
use airhand_proto::session::ByeReason;
use airhand_proto::signal::{
    ClientMsg, NodeLatency, Peer, Reclaim, RelayAssignment, RelayNodeSummary, ServerMsg,
};
use anyhow::{Result, anyhow, bail};
use quinn::Connection;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tracing::{info, warn};

use crate::ServerState;
pub use crate::direct::{DirectHub, HostLink};
pub use crate::lanes::Router;
use crate::net::{self, LinkConfig, Reconnect, Report};
use crate::tasks::OwnedTask;
use crate::wire::{read_msg, write_msg};

pub use crate::secure::{Admission, Gate, IncomingPolicy};
pub use clock::InputClock;
pub use cursor::CursorCache;
pub use pairing::{Paired, Pairing, PairingState, PairingStore};
pub use queue::{Encoded, Outbox, SendError};
pub use session::{
    Acks, Either, Flows, MicSink, PEER_TIMEOUT, Platform, Request, Senders, Start, resolve_view,
    serve,
};
pub use streams::{Admitted, ControllerReceiver, HostStreams, Writer};
pub use terminal::{Pty, PtyControl, SessionTerms, Shells, SpawnError, TermHost};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostCmd {
    KickAll,
    NewCode,
    RefreshAuth,
}

impl HostCmd {
    pub fn reason(self) -> ByeReason {
        match self {
            HostCmd::KickAll | HostCmd::RefreshAuth => ByeReason::Kicked,
            HostCmd::NewCode => ByeReason::CodeChanged,
        }
    }
}

pub trait HostEvents: Send + Sync + 'static {
    fn server(&self, state: ServerState);
    fn host_key(&self) -> Option<[u8; 32]> {
        None
    }
    fn auth_token(&self) -> Option<String> {
        None
    }
    fn hello(&self, _api_url: Option<&str>, _account: Option<&airhand_proto::signal::AccountInfo>) {
    }
    fn auth_changed(&self, _account: Option<&airhand_proto::signal::AccountInfo>) {}
    fn unbound(&self, _device_id: &str) {}
    fn registered(&self, code: Reclaim, changed: bool) -> impl Future<Output = ()> + Send;
    fn released(&self) -> impl Future<Output = ()> + Send;
    fn ended(&self, session_id: u64);
    fn offline(&self);
    fn kicked(&self, _cmd: HostCmd) {}
}

#[derive(Clone)]
pub(crate) struct HostSessionCollector {
    pub(crate) started_at: Instant,
    pub(crate) socks5_proxy: bool,
    pub(crate) primary_kind: crate::paths::PathKind,
    pub(crate) alt_local_addr: Option<SocketAddr>,
    pub(crate) tun_env: crate::bypass::TunEnvironment,
    pub(crate) paths: crate::paths::Paths,
    pub(crate) frames: Vec<Arc<write::FrameStreams>>,
    pub(crate) local_addr: Option<SocketAddr>,
    pub(crate) relay_node_id: Option<String>,
    pub(crate) direct_debug: Arc<Mutex<crate::debug::HostDirectState>>,
    pub(crate) platform: Option<Arc<dyn crate::debug::HostPlatformDebug>>,
}

impl HostSessionCollector {
    fn snapshot(&self, node_latencies: Vec<NodeLatency>) -> HostSessionDebug {
        let mut snap = self
            .platform
            .as_ref()
            .map(|p| p.snapshot())
            .unwrap_or_default();
        for s in &mut snap.streams {
            if let Some(fs) = self.frames.get(s.stream as usize) {
                s.active_frame_streams = fs.len();
            }
        }
        let mut direct_state = self.direct_debug.lock().unwrap().clone();
        if self.paths.media_is_direct() {
            direct_state.media_path = "direct".into();
        } else if direct_state.media_path.is_empty() {
            direct_state.media_path = "relay".into();
        }
        let addr_for = |kind: crate::paths::PathKind| {
            if kind == self.primary_kind {
                self.local_addr
            } else {
                self.alt_local_addr.or(self.local_addr)
            }
        };
        let direct_local = addr_for(self.paths.active_direct_kind().unwrap_or(self.primary_kind));
        let direct_quic = self
            .paths
            .direct()
            .map(|c| crate::debug::quic_stats(&c, direct_local));
        let alt_direct_quic = self
            .paths
            .alt_direct()
            .map(|(c, k)| crate::debug::quic_stats(&c, addr_for(k)));
        let relay_quic = Some(crate::debug::quic_stats(self.paths.relay(), self.local_addr));
        HostSessionDebug {
            hostname: snap.hostname,
            os: if snap.os.is_empty() {
                std::env::consts::OS.to_string()
            } else {
                snap.os
            },
            version: snap.version,
            platform: snap.platform,
            session_kind: snap.session_kind,
            uptime_secs: self.started_at.elapsed().as_secs(),
            socks5_proxy: self.socks5_proxy,
            relay_node_id: self.relay_node_id.clone(),
            relay_quic,
            direct: direct_state.into_proto(direct_quic, alt_direct_quic),
            audio_enabled: snap.audio_enabled,
            mic_active: snap.mic_active,
            awdl_active: snap.awdl_active,
            streams: snap.streams,
            node_latencies,
            tun_detected: Some(self.tun_env.tun_detected),
            tun_iface: self.tun_env.tun_iface.clone(),
            physical_uplink: self.tun_env.physical.as_ref().map(|u| u.display_label()),
            tun_bypass_status: Some(self.tun_env.status.clone()),
            signaling_path_kind: Some(self.primary_kind.label().to_string()),
            codec_diagnostics: snap.codec_diagnostics,
        }
    }
}

pub(crate) struct HostDebugGuard {
    session_id: u64,
    collector: Arc<HostSessionCollector>,
    registry: Option<Arc<HostDebugRegistry>>,
}

impl Drop for HostDebugGuard {
    fn drop(&mut self) {
        if let Some(reg) = &self.registry {
            let mut sessions = reg.sessions.lock().unwrap();
            if sessions
                .get(&self.session_id)
                .is_some_and(|c| Arc::ptr_eq(c, &self.collector))
            {
                sessions.remove(&self.session_id);
            }
        }
    }
}

#[derive(Clone, Default)]
pub struct HostDebugSlot {
    registry: Option<Arc<HostDebugRegistry>>,
}

impl HostDebugSlot {
    pub(crate) fn socks5_proxy(&self) -> bool {
        self.registry.as_ref().is_some_and(|r| r.socks5_proxy)
    }

    pub(crate) fn signaling_path_kind(&self) -> crate::paths::PathKind {
        self.registry
            .as_ref()
            .map(|r| r.signaling_path_kind)
            .unwrap_or_default()
    }

    pub(crate) fn alt_local_addr(&self) -> Option<SocketAddr> {
        self.registry.as_ref().and_then(|r| r.alt_local_addr)
    }

    pub(crate) fn tun_env(&self) -> crate::bypass::TunEnvironment {
        self.registry
            .as_ref()
            .map(|r| r.tun_env.clone())
            .unwrap_or_default()
    }

    pub(crate) fn register(
        &self,
        session_id: u64,
        collector: Arc<HostSessionCollector>,
    ) -> HostDebugGuard {
        if let Some(reg) = &self.registry {
            reg.sessions
                .lock()
                .unwrap()
                .insert(session_id, collector.clone());
        }
        HostDebugGuard {
            session_id,
            collector,
            registry: self.registry.clone(),
        }
    }
}

pub(crate) struct HostDebugRegistry {
    socks5_proxy: bool,
    signaling_path_kind: crate::paths::PathKind,
    alt_local_addr: Option<SocketAddr>,
    tun_env: crate::bypass::TunEnvironment,
    sessions: Mutex<HashMap<u64, Arc<HostSessionCollector>>>,
    last_latencies: Mutex<Vec<NodeLatency>>,
}

impl HostDebugRegistry {
    fn new(
        socks5_proxy: bool,
        signaling_path_kind: crate::paths::PathKind,
        alt_local_addr: Option<SocketAddr>,
        tun_env: crate::bypass::TunEnvironment,
    ) -> Self {
        Self {
            socks5_proxy,
            signaling_path_kind,
            alt_local_addr,
            tun_env,
            sessions: Mutex::default(),
            last_latencies: Mutex::default(),
        }
    }

    fn slot(self: &Arc<Self>) -> HostDebugSlot {
        HostDebugSlot {
            registry: Some(self.clone()),
        }
    }

    fn set_latencies(&self, latencies: &[NodeLatency]) {
        *self.last_latencies.lock().unwrap() = latencies.to_vec();
    }

    fn collect(&self, session_id: u64) -> PeerDebugEnvelope {
        let collector = self.sessions.lock().unwrap().get(&session_id).cloned();
        let latencies = self.last_latencies.lock().unwrap().clone();
        match collector {
            Some(c) => PeerDebugEnvelope {
                found: true,
                host: Some(c.snapshot(latencies)),
                controller: None,
                error: None,
            },
            None => PeerDebugEnvelope {
                found: false,
                host: None,
                controller: None,
                error: Some("session not active on host".into()),
            },
        }
    }
}

pub struct Incoming {
    pub conn: Connection,
    pub router: Arc<Router>,
    pub session_id: u64,
    pub init: Vec<u8>,
    pub code: u32,
    pub peer: Peer,
    pub kick: watch::Receiver<ByeReason>,
    pub direct: Option<HostLink>,
    pub file_limit: Option<u64>,
    pub same_account: bool,
    pub endpoint: quinn::Endpoint,
    pub relays: Vec<RelayAssignment>,
    pub debug: HostDebugSlot,
}

pub async fn run<E, S, F>(
    link: Arc<LinkConfig>,
    keep: bool,
    reclaim: Option<Reclaim>,
    events: Arc<E>,
    session: S,
    mut cmds: mpsc::UnboundedReceiver<HostCmd>,
) where
    E: HostEvents,
    S: Fn(Incoming) -> F + Send + Sync + 'static,
    F: Future<Output = ()> + Send + 'static,
{
    let report: Report = {
        let e = events.clone();
        Arc::new(move |s| e.server(s))
    };
    let mut reconnect = Reconnect::new(report);
    let mut id = Identity {
        reclaim,
        rekey: false,
    };
    loop {
        while let Ok(cmd) = cmds.try_recv() {
            match cmd {
                HostCmd::NewCode => {
                    id.reclaim = None;
                    id.rekey = false;
                    events.kicked(cmd);
                    events.released().await;
                }
                HostCmd::KickAll => {
                    if id.reclaim.is_some() {
                        id.rekey = true;
                    }
                    events.kicked(cmd);
                }
                HostCmd::RefreshAuth => {}
            }
        }
        reconnect.begin();
        let result = connect_once(&link, keep, &mut id, &*events, &session, &mut cmds).await;
        events.offline();
        reconnect.end("host", result).await;
    }
}

struct Identity {
    reclaim: Option<Reclaim>,
    rekey: bool,
}

async fn connect_once<E, S, F>(
    link: &LinkConfig,
    keep: bool,
    id: &mut Identity,
    events: &E,
    session: &S,
    cmds: &mut mpsc::UnboundedReceiver<HostCmd>,
) -> Result<()>
where
    E: HostEvents,
    S: Fn(Incoming) -> F,
    F: Future<Output = ()> + Send + 'static,
{
    let register = ClientMsg::Register {
        reclaim: id.reclaim,
        keep,
        rekey: id.rekey && id.reclaim.is_some(),
        host_key: events.host_key(),
    };
    let mut link_with_auth = link.clone();
    link_with_auth.auth_token = events.auth_token();
    let mut sig = net::connect_signal(&link_with_auth, Role::Host, Some(&register)).await?;
    events.hello(sig.api_url.as_deref(), sig.account.as_ref());
    let reclaim = &mut id.reclaim;

    let (tx, mut rx) = mpsc::channel::<ServerMsg>(16);
    let mut recv = sig.recv;
    let _reader = OwnedTask(tokio::spawn(async move {
        let mut buf = Vec::new();
        while let Ok(Some(m)) = read_msg::<_, ServerMsg>(&mut recv, MAX_SIGNAL_MSG, &mut buf).await
        {
            if tx.send(m).await.is_err() {
                break;
            }
        }
    }));

    let first = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .map_err(|_| anyhow!("registration timed out"))?;
    let Some(first) = first else {
        match tokio::time::timeout(Duration::from_secs(2), sig.conn.closed()).await {
            Ok(quinn::ConnectionError::ApplicationClosed(c)) => bail!(
                "the server refused to register: {}",
                String::from_utf8_lossy(&c.reason)
            ),
            Ok(e) => bail!("the server closed the connection before registering: {e}"),
            Err(_) => bail!("the server closed the control stream before registering"),
        }
    };
    let ServerMsg::Registered { code, secret } = first else {
        bail!("registration failed: {first:?}");
    };
    if reclaim.is_some_and(|r| r.code != code) {
        info!("the previous control code isn't available anymore, got a new one");
    }
    let got = Reclaim { code, secret };
    let changed = *reclaim != Some(got);
    if id.rekey {
        info!(
            code,
            "the server changed this host's secret while registering"
        );
    }
    id.rekey = false;
    *reclaim = Some(got);
    events.registered(got, changed).await;
    info!(code, "host connected to the server");
    events.server(ServerState::Connected);
    let (router, _router) = Router::start(&sig.conn);
    let direct = if link.socks5_proxy.is_none() {
        DirectHub::start_with_alt(
            &sig.endpoint,
            &sig.punch,
            &sig.conn,
            sig.primary_kind,
            sig.alt_direct.clone(),
            sig.bypass_server_addrs.clone(),
        )
        .inspect_err(|e| warn!("direct paths are unavailable: {e:#}"))
        .ok()
    } else {
        None
    };
    if let Some((ref hub, _)) = direct {
        hub.update_reflectors(sig.server_addrs.clone());
        hub.update_bypass_reflectors(sig.bypass_server_addrs.clone());
        hub.set_direct_hints(link.direct_hints.clone());
    }

    let allow_probe = link.socks5_proxy.is_none();
    let (probe_tx, mut probe_rx) = mpsc::channel::<Vec<RelayNodeSummary>>(4);
    let (lat_tx, mut lat_rx) = mpsc::channel::<Vec<NodeLatency>>(4);
    let probe_hub = direct.as_ref().map(|(h, _)| h.clone());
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
                    if let Some(ref hub) = probe_hub {
                        let refls = crate::probe::resolve_reflectors(&base_addrs, &nodes).await;
                        hub.update_reflectors(refls);
                        if let Some(ref up) = physical_uplink {
                            let bypass_refls = crate::probe::resolve_reflectors_with_uplink(
                                &bypass_base_addrs,
                                &nodes,
                                Some(up),
                            )
                            .await;
                            hub.update_bypass_reflectors(bypass_refls);
                        }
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
                if !latencies.is_empty() && lat_tx.send(latencies).await.is_err() {
                    break;
                }
            }
        }
    }));
    if allow_probe && !sig.relay_nodes.is_empty() {
        let _ = probe_tx.try_send(sig.relay_nodes);
    }

    const MAX_SESSIONS: usize = 32;
    const SIGNAL_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

    async fn write_signal(send: &mut quinn::SendStream, msg: &ClientMsg) -> Result<()> {
        tokio::time::timeout(SIGNAL_WRITE_TIMEOUT, write_msg(send, msg))
            .await
            .map_err(|_| anyhow!("timed out writing a signaling message"))??;
        Ok(())
    }

    let mut sessions: JoinSet<u64> = JoinSet::new();
    let alt_local_addr = sig.alt_direct.as_ref().and_then(|a| a.endpoint.local_addr().ok());
    let debug_reg = Arc::new(HostDebugRegistry::new(
        link.socks5_proxy.is_some(),
        sig.primary_kind,
        alt_local_addr,
        sig.tun_env,
    ));
    let (kick_tx, _) = watch::channel(ByeReason::Kicked);
    let wake_supported = sig.wake_lan && cfg!(any(target_os="windows",target_os="macos",target_os="linux"));
    let mut wake_enabled = wake_supported && sig.account.is_some();
    let mut wake_interval = tokio::time::interval(Duration::from_secs(90));
    wake_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut wake_jobs = JoinSet::new();
    let mut rekey_again = false;
    loop {
        tokio::select! {
            _ = wake_interval.tick(), if wake_enabled && wake_jobs.is_empty() => {
                wake_jobs.spawn_blocking(|| (None, wake::discover()));
            }
            Some(result) = wake_jobs.join_next(), if !wake_jobs.is_empty() => {
                if let Ok((job,adapters)) = result && wake_enabled {
                    let msg = match job {
                        Some((request,target)) => ClientMsg::WakeResult { request, sent: wake::send(&target,&adapters) },
                        None => ClientMsg::WakeReport { networks: adapters.into_iter().map(|a|a.network).collect() },
                    };
                    write_signal(&mut sig.send, &msg).await?;
                }
            }
            Some(latencies) = lat_rx.recv() => {
                debug_reg.set_latencies(&latencies);
                write_signal(&mut sig.send, &ClientMsg::ReportLatency { latencies }).await?;
            }
            msg = rx.recv() => match msg {
                Some(ServerMsg::Incoming {
                    session_id,
                    peer,
                    observed,
                    init,
                    file_limit,
                    same_account,
                    relays,
                }) => {
                    while let Some(done) = sessions.try_join_next() {
                        if let Ok(id) = done {
                            events.ended(id);
                        }
                    }
                    if sessions.len() >= MAX_SESSIONS {
                        warn!(
                            session_id,
                            sessions = sessions.len(),
                            "ignoring incoming session: too many concurrent sessions"
                        );
                        continue;
                    }
                    info!(session_id, name = %peer.name, ip = %peer.ip, same_account, relays = relays.len(), "controller wants to connect");
                    let run = session(Incoming {
                        conn: sig.conn.clone(),
                        router: router.clone(),
                        session_id,
                        init,
                        code,
                        peer,
                        kick: kick_tx.subscribe(),
                        direct: direct.as_ref().map(|(hub, _)| HostLink {
                            hub: hub.clone(),
                            observed,
                        }),
                        file_limit,
                        same_account,
                        endpoint: sig.endpoint.clone(),
                        relays,
                        debug: debug_reg.slot(),
                    });
                    sessions.spawn(async move {
                        run.await;
                        session_id
                    });
                }
                Some(ServerMsg::RelayNodes { nodes }) => {
                    let _ = probe_tx.try_send(nodes);
                }
                Some(ServerMsg::Rekeyed { secret }) => {
                    let got = Reclaim { code, secret };
                    *reclaim = Some(got);
                    events.registered(got, true).await;
                    id.rekey = std::mem::take(&mut rekey_again);
                    if id.rekey {
                        write_signal(&mut sig.send, &ClientMsg::Rekey { secret }).await?;
                    }
                    info!(code, "the server changed this host's secret, old reconnect tokens are void");
                }
                Some(ServerMsg::WakeLan {request,target}) if wake_enabled => {
                    // Recheck the gateway at dispatch: a laptop may have moved since the last report.
                    if target.valid() && wake_jobs.len()<2 {
                        wake_jobs.spawn_blocking(move || (Some((request,target)),wake::discover()));
                    } else {
                        write_signal(&mut sig.send,&ClientMsg::WakeResult{request,sent:false}).await?;
                    }
                }
                Some(ServerMsg::DeviceUnbound { device_id }) => {
                    wake_enabled=false;
                    wake_jobs=JoinSet::new();
                    info!(%device_id, "server unbound this host from its account");
                    events.unbound(&device_id);
                }
                Some(ServerMsg::AuthResult { account }) => {
                    wake_jobs=JoinSet::new();
                    wake_enabled = wake_supported && account.is_some();
                    wake_interval.reset_immediately();
                    events.auth_changed(account.as_ref());
                }
                Some(ServerMsg::SessionDebugRequest { req_id, session_id }) => {
                    let envelope = debug_reg.collect(session_id);
                    let payload_json = serde_json::to_string(&envelope).unwrap_or_default();
                    write_signal(
                        &mut sig.send,
                        &ClientMsg::SessionDebugReport {
                            req_id,
                            session_id,
                            payload_json,
                        },
                    )
                    .await?;
                }
                Some(other) => warn!("ignoring server message: {other:?}"),
                None => match sig.conn.close_reason() {
                    Some(reason) => bail!(reason),
                    None => bail!("the server closed the control stream"),
                },
            },
            Some(done) = sessions.join_next() => {
                if let Ok(id) = done {
                    events.ended(id);
                }
            }
            Some(cmd) = cmds.recv() => {
                info!(?cmd, "command from the local user");
                if cmd == HostCmd::RefreshAuth {
                    wake_enabled=false;
                    wake_jobs=JoinSet::new();
                    write_signal(
                        &mut sig.send,
                        &ClientMsg::Authenticate {
                            token: events.auth_token(),
                        },
                    )
                    .await?;
                    continue;
                }
                if cmd == HostCmd::KickAll {
                    if id.rekey {
                        rekey_again = true;
                    } else {
                        id.rekey = true;
                        let saved = reclaim.expect("set when registered");
                        write_signal(&mut sig.send, &ClientMsg::Rekey { secret: saved.secret }).await?;
                    }
                }
                events.kicked(cmd);
                kick_tx.send_replace(cmd.reason());
                if cmd == HostCmd::NewCode {
                    let _ = tokio::time::timeout(Duration::from_millis(800), async {
                        while sessions.join_next().await.is_some() {}
                    })
                    .await;
                    let release = async {
                        write_msg(&mut sig.send, &ClientMsg::Release).await?;
                        let _ = sig.send.finish();
                        sig.conn.closed().await;
                        anyhow::Ok(())
                    };
                    let _ = tokio::time::timeout(Duration::from_secs(2), release).await;
                    *reclaim = None;
                    events.released().await;
                    sig.conn.close(quinn::VarInt::from_u32(0), b"new code");
                    return Ok(());
                }
            }
            reason = sig.conn.closed() => bail!(reason),
        }
    }
}
