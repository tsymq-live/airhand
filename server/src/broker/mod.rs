//! 信令与会话中转。
//!
//! 服务器只做三件事（并在可选账号模式下提供身份认证、同账号免配对证明、纯游客限速与运行期审计控制）：
//! 1. 为被控端分配 6 位控制码（断线重连可取回原控制码；保存了控制码的被控端一直为它保留，见 [`crate::codes`]）；
//! 2. 控制端按控制码发起会话时通知被控端；
//! 3. 把一端开过来的通道（单向流）转给另一端，以 `Bytes` 块为单位零拷贝透传；会话的数据报（声音、探测，见
//!    `airhand_proto::datagram`）按开头的会话 ID 在两端之间原样转发（见 [`relay`]）。
//!
//! 中转只读会话 ID 和通道编号，据此设置优先级、限制并发、统计字节并按需执行纯游客限速；不解析端到端密文或握手。
//! 任一端的控制通道结束时关闭会话。
//!
//! # 锁
//!
//! 状态都在 [`Broker`] 的几把同步锁里，拿着锁从不 `await`。同时拿几把的时候按 [`lock::Rank`] 的顺序：
//!
//! ```text
//! hosts → reserved → sessions → bindings → waiters → controllers → failures → connects → new_codes → conns
//! ```

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airhand_link::wire::{read_frame, write_msg};
use airhand_proto::framing;
use airhand_proto::signal::{AccountInfo, ClientHello, ServerHello, ServerMsg};
use airhand_proto::{MAX_SIGNAL_MSG, Role, SIGNAL_VERSION};
use anyhow::{Context, Result, bail};
use quinn::{SendStream, VarInt};
use serde::Serialize;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;
use tracing::{debug, info, warn};

use crate::codes::{Barrier, Bindings};
use crate::nodes::{NodeManager, ServerMode};
use crate::settings::{RuntimeSettings, SettingsDefaults};
use crate::store::Store;

pub mod debug;
mod limits;
mod lock;
mod registry;
pub(crate) mod relay;
#[cfg(test)]
mod tests;
pub mod throttle;
mod tokens;

use limits::{Limiter, limiter_key};
use lock::{Rank, Ranked};
use registry::{ControllerConn, CtrlAccount, HostAccount, HostConn, HostEntry, Reserved, Waiter};
use relay::Session;
use throttle::{BandwidthPoint, BandwidthTracker};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

const PERSIST_WAIT: Duration = Duration::from_secs(6);

mod close {
    pub const REPLACED: u32 = 2;
    pub const SIGNAL: u32 = 3;
    pub const REGISTER_REFUSED: u32 = 4;
    #[allow(dead_code)]
    pub const TOO_MANY_CONNECTIONS: u32 = 5;
}

pub struct Config {
    pub max_sessions_per_host: usize,
    pub db: Option<std::path::PathBuf>,
    pub max_conns_per_ip: usize,
    pub new_codes_per_ip: usize,
    pub connects_per_minute: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    pub file_limit: Option<u64>,
}

impl Config {
    pub const DEFAULT_MAX_CONNS_PER_IP: usize = 128;
    pub const DEFAULT_NEW_CODES_PER_IP: usize = 30;
    pub const DEFAULT_CONNECTS_PER_MINUTE: usize = 6;
    #[cfg_attr(not(test), allow(dead_code))]
    pub const DEFAULT_FILE_LIMIT: u64 = 50 << 20;
}

#[derive(Clone)]
pub(super) struct SignalTx {
    tx: mpsc::Sender<ServerMsg>,
    conn: quinn::Connection,
}

impl SignalTx {
    pub(super) fn send(&self, msg: ServerMsg) -> Result<(), ()> {
        self.tx.try_send(msg).map_err(|_| {
            self.conn
                .close(VarInt::from_u32(close::SIGNAL), b"signal queue overflow");
        })
    }
}

pub(super) type DebugWaiterKey = (u64, u64, u32);
pub(super) const MAX_RECENTLY_KICKED_EDGE: usize = 4096;
pub(super) const MAX_REVOKED_SECRETS: usize = 100_000;

pub struct Broker {
    cfg: Config,
    mode: ServerMode,
    key: [u8; 32],
    hosts: Ranked<HashMap<u32, HostEntry>>,
    reserved: Ranked<HashMap<u32, Reserved>>,
    sessions: Ranked<HashMap<u64, Session>>,
    bindings: Ranked<Bindings>,
    waiters: Ranked<HashMap<u32, Vec<Waiter>>>,
    controllers: Ranked<HashMap<String, Vec<ControllerConn>>>,
    failures: Limiter,
    connects: Limiter<(std::net::IpAddr, u32)>,
    new_codes: Limiter,
    conns: Ranked<HashMap<std::net::IpAddr, usize>>,
    next_conn: AtomicU64,
    file_bytes: Arc<AtomicU64>,
    relay_bytes: Arc<AtomicU64>,
    bandwidth: Arc<BandwidthTracker>,
    cluster_bandwidth: Arc<BandwidthTracker>,
    nodes: Arc<NodeManager>,
    store: Arc<Store>,
    settings: Arc<RuntimeSettings>,
    started_at: Instant,
    cert_fingerprint: String,
    debug_waiters: Mutex<HashMap<DebugWaiterKey, oneshot::Sender<String>>>,
    recently_kicked_edge: Mutex<HashMap<u64, (Vec<String>, Instant)>>,
    revoked_secrets: Mutex<HashSet<[u8; 16]>>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub hosts: usize,
    pub sessions: usize,
    pub starting: usize,
    pub fixed: usize,
    pub retired: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnlineHostSnapshot {
    pub code: u32,
    pub name: String,
    pub os: String,
    pub device_id: Option<String>,
    pub user_id: Option<String>,
    pub username: Option<String>,
    pub active_sessions: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveSessionSnapshot {
    pub session_id: String,
    pub host_code: u32,
    pub host_device_id: Option<String>,
    pub host_user_id: Option<String>,
    pub host_name: String,
    pub host_ip: String,
    pub controller_user_id: Option<String>,
    pub controller_username: Option<String>,
    pub controller_name: String,
    pub controller_ip: String,
    pub same_account: bool,
    pub guest_throttled: bool,
    pub throttle_kbps: Option<u64>,
    pub relay_node_id: Option<String>,
    pub relay_node_name: String,
    pub path_mode: &'static str,
    pub started_at: i64,
    pub duration_secs: u64,
    pub relay_bytes: u64,
    pub file_bytes: u64,
    pub current_bps: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnlineDeviceLive {
    pub code: u32,
    pub name: String,
    pub os: String,
    pub active_sessions: usize,
}

async fn writer_loop(
    mut send: SendStream,
    mut rx: mpsc::Receiver<ServerMsg>,
    mut nodes_rx: tokio::sync::watch::Receiver<Vec<airhand_proto::signal::RelayNodeSummary>>,
) {
    nodes_rx.borrow_and_update();
    loop {
        tokio::select! {
            biased;
            msg = rx.recv() => match msg {
                Some(msg) => {
                    if write_msg(&mut send, &msg).await.is_err() {
                        break;
                    }
                }
                None => break,
            },
            res = nodes_rx.changed() => {
                if res.is_err() {
                    break;
                }
                let nodes = nodes_rx.borrow_and_update().clone();
                if write_msg(&mut send, &ServerMsg::RelayNodes { nodes }).await.is_err() {
                    break;
                }
            }
        }
    }
}

impl Broker {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(cfg: Config) -> Result<Arc<Self>> {
        let bindings = Bindings::open(cfg.db.as_deref())?;
        let defaults = SettingsDefaults {
            file_limit_bytes: cfg.file_limit,
            guest_file_limit_bytes: cfg.file_limit,
            ..Default::default()
        };
        let store = Store::open(cfg.db.as_deref(), defaults)?;
        Self::with_bindings_and_store(cfg, bindings, store, String::new(), ServerMode::Full)
    }

    #[allow(dead_code)]
    pub fn with_store(
        cfg: Config,
        store: Arc<Store>,
        cert_fingerprint: String,
    ) -> Result<Arc<Self>> {
        Self::with_store_and_mode(cfg, store, cert_fingerprint, ServerMode::Full)
    }

    pub fn with_store_and_mode(
        cfg: Config,
        store: Arc<Store>,
        cert_fingerprint: String,
        mode: ServerMode,
    ) -> Result<Arc<Self>> {
        let bindings = Bindings::open(cfg.db.as_deref())?;
        Self::with_bindings_and_store(cfg, bindings, store, cert_fingerprint, mode)
    }

    fn with_bindings_and_store(
        cfg: Config,
        bindings: Bindings,
        store: Arc<Store>,
        cert_fingerprint: String,
        mode: ServerMode,
    ) -> Result<Arc<Self>> {
        let settings = store.settings();
        let nodes = NodeManager::new(store.ticket_signer());
        Ok(Arc::new(Self {
            cfg,
            mode,
            key: bindings.server_key(),
            hosts: Ranked::default_with(Rank::Hosts),
            reserved: Ranked::default_with(Rank::Reserved),
            sessions: Ranked::default_with(Rank::Sessions),
            bindings: Ranked::new(Rank::Bindings, bindings),
            waiters: Ranked::default_with(Rank::Waiters),
            controllers: Ranked::default_with(Rank::Controllers),
            failures: Limiter::new(Rank::Failures, limits::FAIL_WINDOW),
            connects: Limiter::new(Rank::Connects, limits::CONNECT_WINDOW),
            new_codes: Limiter::new(Rank::NewCodes, limits::NEW_CODE_WINDOW),
            conns: Ranked::default_with(Rank::Conns),
            next_conn: AtomicU64::new(1),
            file_bytes: Arc::default(),
            relay_bytes: Arc::default(),
            bandwidth: Arc::default(),
            cluster_bandwidth: Arc::default(),
            nodes,
            store,
            settings,
            started_at: Instant::now(),
            cert_fingerprint,
            debug_waiters: Mutex::default(),
            recently_kicked_edge: Mutex::default(),
            revoked_secrets: Mutex::default(),
        }))
    }

    pub fn mode(&self) -> ServerMode {
        self.mode
    }

    pub fn nodes(&self) -> &Arc<NodeManager> {
        &self.nodes
    }

    pub fn settings(&self) -> &Arc<RuntimeSettings> {
        &self.settings
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    pub fn cert_fingerprint(&self) -> &str {
        &self.cert_fingerprint
    }

    pub fn uptime_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }

    pub async fn janitor(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut next_sweep = Instant::now();
        let mut next_db_cleanup = Instant::now();
        let mut next_expiry = Instant::now();
        loop {
            tick.tick().await;
            self.bandwidth.tick_1s();
            let (center_bps, _) = self.bandwidth.snapshot();
            let (edge_bps, _, _, _) = self.nodes.aggregate_runtime_stats();
            self.cluster_bandwidth
                .tick_1s_with_extra(center_bps.saturating_add(edge_bps));
            self.tick_session_rates();
            let now = Instant::now();
            if now >= next_sweep {
                self.expire_reserved(now);
                self.expire_sessions(now);
                {
                    let mut kicked = self.recently_kicked_edge.lock().unwrap();
                    kicked.retain(|_, (_, ts)| {
                        now.saturating_duration_since(*ts) < Duration::from_secs(60)
                    });
                }
                for stale_node_id in self.nodes.sweep_stale_nodes(Duration::from_secs(30)) {
                    self.handle_edge_node_offline(&stale_node_id);
                    let store = self.store.clone();
                    tokio::spawn(async move {
                        let _ = store.mark_relay_node_offline(&stale_node_id).await;
                    });
                }
                self.failures.cleanup();
                self.connects.cleanup();
                self.new_codes.cleanup();
                next_sweep = now + Duration::from_secs(5);
            }
            if now >= next_db_cleanup {
                let _ = self.store.cleanup_expired_sessions().await;
                let _ = self.store.cleanup_expired_email_codes().await;
                next_db_cleanup = now + Duration::from_secs(60);
            }
            if now >= next_expiry {
                self.expire_bindings();
                if let Err(err) = self.store.purge_expired_logs().await {
                    tracing::warn!(err = ?err, "failed to purge expired logs");
                }
                next_expiry = now + Duration::from_secs(3600);
            }
        }
    }

    async fn persisted(&self, barrier: Barrier) {
        if !barrier.wait(PERSIST_WAIT).await {
            warn!(
                "control code database: still not written after {} s, carrying on without waiting \
                 (the change already applies, and is still being written)",
                PERSIST_WAIT.as_secs()
            );
        }
    }

    pub async fn flush_bindings(&self) {
        let barrier = self.bindings.lock().barrier();
        self.persisted(barrier).await;
    }

    pub fn stats(&self) -> Stats {
        let hosts = self.hosts.lock().len();
        let (sessions, starting) = self.session_counts();
        let (fixed, retired) = {
            let bindings = self.bindings.lock();
            (bindings.len(), bindings.retired_len())
        };
        Stats {
            hosts,
            sessions,
            starting,
            fixed,
            retired,
        }
    }

    pub fn relayed_file_bytes(&self) -> u64 {
        self.file_bytes.load(Ordering::Relaxed)
    }

    pub fn relay_total_bytes(&self) -> u64 {
        self.relay_bytes.load(Ordering::Relaxed)
    }

    pub fn cluster_bandwidth_snapshot(&self) -> (u64, Vec<BandwidthPoint>) {
        let (center_bps, _) = self.bandwidth.snapshot();
        let (edge_bps, _, _, _) = self.nodes.aggregate_runtime_stats();
        let (_, history) = self.cluster_bandwidth.snapshot();
        (center_bps.saturating_add(edge_bps), history)
    }

    pub async fn handle_incoming(self: Arc<Self>, incoming: quinn::Incoming) {
        let peer = incoming.remote_address();
        let Some(_slot) = self.admit(limiter_key(peer.ip())) else {
            info!(%peer, "too many connections from this network, refusing");
            incoming.refuse();
            return;
        };
        let conn = match timeout(HANDSHAKE_TIMEOUT, incoming).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                debug!(%peer, "handshake failed: {e}");
                return;
            }
            Err(_) => {
                debug!(%peer, "handshake timed out");
                return;
            }
        };
        if let Err(e) = self.handle_conn(conn.clone(), peer).await {
            debug!(%peer, "connection ended: {e:#}");
        }
        conn.close(VarInt::from_u32(0), b"bye");
    }

    async fn handle_conn(
        self: &Arc<Self>,
        conn: quinn::Connection,
        peer: SocketAddr,
    ) -> Result<()> {
        let conn_id = self.next_conn.fetch_add(1, Ordering::Relaxed);
        let (mut send, mut recv) = timeout(HANDSHAKE_TIMEOUT, conn.accept_bi())
            .await
            .context("timed out waiting for the control stream")??;
        let mut buf = Vec::new();
        let got = timeout(
            HANDSHAKE_TIMEOUT,
            read_frame(&mut recv, MAX_SIGNAL_MSG, &mut buf),
        )
        .await
        .context("timed out waiting for Hello")??;
        if !got {
            bail!("peer closed the stream");
        }
        let ClientHello {
            version,
            role,
            mut name,
            mut os,
            auth_token,
        } = framing::decode_known(&buf).context("the first message must be Hello")?;
        if version != SIGNAL_VERSION {
            let hello = ServerHello::new(self.settings.file_limit())
                .with_api_url(self.settings.public_api_url());
            write_msg(&mut send, &hello).await?;
            info!(%peer, version, "rejected client: signal version mismatch");
            send.finish()?;
            let _ = timeout(HANDSHAKE_TIMEOUT, send.stopped()).await;
            return Ok(());
        }
        anyhow::ensure!(role.is_known(), "unknown role {role:?}");
        for field in [&mut name, &mut os] {
            if let Some((end, _)) = field.char_indices().nth(64) {
                field.truncate(end);
            }
        }

        let (host_account, ctrl_account, account_info) = match (
            role,
            auth_token
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        ) {
            (Role::Host, Some(tok)) => match self.store.verify_device_token(tok).await {
                Ok(Some(v)) => {
                    let info = AccountInfo {
                        user_id: v.user_id.clone(),
                        username: v.username.clone(),
                    };
                    let acct = HostAccount {
                        user_id: v.user_id,
                        username: v.username,
                        device_id: v.device_id,
                        preferred_node_id: v.preferred_node_id,
                    };
                    (Some(acct), None, Some(info))
                }
                _ => (None, None, None),
            },
            (Role::Controller, Some(tok)) => match self.store.verify_user_token(tok).await {
                Ok(Some(v)) => {
                    let info = AccountInfo {
                        user_id: v.user_id.clone(),
                        username: v.username.clone(),
                    };
                    let acct = CtrlAccount {
                        user_id: v.user_id,
                        username: v.username,
                        session_id: v.session_id,
                    };
                    (None, Some(acct), Some(info))
                }
                _ => (None, None, None),
            },
            _ => (None, None, None),
        };

        let mut hello = ServerHello::new(self.settings.file_limit())
            .with_api_url(self.settings.public_api_url())
            .with_account(account_info)
            .with_relay_nodes(self.nodes.healthy_summaries());
        if role == Role::Host {
            hello.wake_lan = Some(true);
        }
        write_msg(&mut send, &hello).await?;
        info!(%peer, conn_id, ?role, %name, %os, version, authenticated = host_account.is_some() || ctrl_account.is_some(), "client connected");

        let (tx, rx) = mpsc::channel::<ServerMsg>(64);
        let tx = SignalTx {
            tx,
            conn: conn.clone(),
        };
        let nodes_rx = self.nodes.subscribe_nodes();
        let writer_conn = conn.clone();
        let writer = tokio::spawn(async move {
            writer_loop(send, rx, nodes_rx).await;
            writer_conn.close(VarInt::from_u32(close::SIGNAL), b"signal writer ended");
        });
        let acceptor = tokio::spawn(self.clone().accept_lanes(conn.clone(), conn_id, role));
        let datagrams = tokio::spawn(self.clone().relay_datagrams(conn.clone(), conn_id));

        let mut host_code = None;
        let res = match role {
            Role::Host => {
                let host = HostConn {
                    conn: &conn,
                    conn_id,
                    peer,
                    name: &name,
                    os: &os,
                    tx: &tx,
                };
                self.host_loop(&host, host_account, recv, &mut buf, &mut host_code)
                    .await
            }
            _ => {
                self.controller_loop(conn_id, peer, name, ctrl_account, tx, recv, &mut buf)
                    .await
            }
        };

        acceptor.abort();
        datagrams.abort();
        writer.abort();
        self.end_conn_sessions(conn_id, "closed");
        if let Some(code) = host_code {
            self.unregister(conn_id, code);
        }
        info!(%peer, conn_id, ?role, "client disconnected");
        res
    }
}
