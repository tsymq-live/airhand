mod clock;
mod cursor;
pub mod pairing;
pub mod queue;
pub mod session;
mod streams;
pub mod terminal;
mod write;

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use airhand_proto::MAX_SIGNAL_MSG;
use airhand_proto::Role;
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
        DirectHub::start(&sig.endpoint, &sig.punch, &sig.conn)
            .inspect_err(|e| warn!("direct paths are unavailable: {e:#}"))
            .ok()
    } else {
        None
    };

    let allow_probe = link.socks5_proxy.is_none();
    let (probe_tx, mut probe_rx) = mpsc::channel::<Vec<RelayNodeSummary>>(4);
    let (lat_tx, mut lat_rx) = mpsc::channel::<Vec<NodeLatency>>(4);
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
                }
                _ = interval.tick() => {
                    if nodes.is_empty() {
                        continue;
                    }
                }
            }
            if !nodes.is_empty() {
                let latencies = crate::probe::probe_nodes(&nodes).await;
                if !latencies.is_empty() && lat_tx.send(latencies).await.is_err() {
                    break;
                }
            }
        }
    }));
    if allow_probe && !sig.relay_nodes.is_empty() {
        let _ = probe_tx.try_send(sig.relay_nodes);
    }

    let mut sessions: JoinSet<u64> = JoinSet::new();
    let (kick_tx, _) = watch::channel(ByeReason::Kicked);
    let mut rekey_again = false;
    loop {
        tokio::select! {
            Some(latencies) = lat_rx.recv() => {
                write_msg(&mut sig.send, &ClientMsg::ReportLatency { latencies }).await?;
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
                        write_msg(&mut sig.send, &ClientMsg::Rekey { secret }).await?;
                    }
                    info!(code, "the server changed this host's secret, old reconnect tokens are void");
                }
                Some(ServerMsg::DeviceUnbound { device_id }) => {
                    info!(%device_id, "server unbound this host from its account");
                    events.unbound(&device_id);
                }
                Some(ServerMsg::AuthResult { account }) => {
                    events.auth_changed(account.as_ref());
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
                    write_msg(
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
                        write_msg(&mut sig.send, &ClientMsg::Rekey { secret: saved.secret }).await?;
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
