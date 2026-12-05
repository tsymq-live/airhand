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

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use airhand_link::wire::{read_frame, write_msg};
use airhand_proto::framing;
use airhand_proto::signal::{AccountInfo, ClientHello, ServerHello, ServerMsg};
use airhand_proto::{MAX_SIGNAL_MSG, Role, SIGNAL_VERSION};
use anyhow::{Context, Result, bail};
use quinn::{SendStream, VarInt};
use serde::Serialize;
use tokio::sync::mpsc;
use tokio::time::timeout;
use tracing::{debug, info, warn};

use crate::codes::{Barrier, Bindings};
use crate::nodes::{NodeManager, ServerMode};
use crate::settings::{RuntimeSettings, SettingsDefaults};
use crate::store::Store;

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

/// 握手、等第一条消息、等会话头最多等这么久
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// 绑定变化等待落盘的最长时间（超过了记日志，按内存里的状态继续）
const PERSIST_WAIT: Duration = Duration::from_secs(6);

/// 关闭连接的原因（QUIC 的应用错误码）
mod close {
    pub const REPLACED: u32 = 2;
    pub const SIGNAL: u32 = 3;
    pub const REGISTER_REFUSED: u32 = 4;
    pub const TOO_MANY_CONNECTIONS: u32 = 5;
}

pub struct Config {
    pub max_sessions_per_host: usize,
    /// 固定控制码的绑定表文件，`None` 表示只在内存里
    pub db: Option<std::path::PathBuf>,
    /// 同一个来源（[`limiter_key`]）最多同时有这么多条连接。
    pub max_conns_per_ip: usize,
    /// 同一个来源（[`limits::registration_key`]）10 分钟内最多分配这么多个**新**控制码
    pub new_codes_per_ip: usize,
    /// 同一个来源（[`limiter_key`]）一分钟内最多向同一台被控端发起这么多个会话
    pub connects_per_minute: usize,
    /// 初始文件中转上限（主要供 `Broker::new` 测试构造器初始化）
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

/// Bounded signaling output. A non-reading peer is disconnected on overflow,
/// rather than retaining arbitrarily many replies or silently losing grants.
#[derive(Clone)]
struct SignalTx {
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

pub struct Broker {
    cfg: Config,
    mode: ServerMode,
    /// 给控制码密钥签名的服务器密钥（随数据库保存，见 [`Bindings::server_key`]）
    key: [u8; 32],
    // 锁的先后见模块说明的"锁"（按字段的顺序排）
    /// 在线的被控端（控制码 → 登记）
    hosts: Ranked<HashMap<u32, HostEntry>>,
    /// 掉线后保留着的控制码
    reserved: Ranked<HashMap<u32, Reserved>>,
    /// 会话（会话 ID → 两端），从服务器批准到控制通道结束：转发通道和数据报用
    sessions: Ranked<HashMap<u64, Session>>,
    /// 固定的控制码
    bindings: Ranked<Bindings>,
    /// 控制码 → 等它上线的控制端
    waiters: Ranked<HashMap<u32, Vec<Waiter>>>,
    /// 已登录控制端连接（user_id → 连接列表，用于推送同账号设备在线状态及强制登出）
    controllers: Ranked<HashMap<String, Vec<ControllerConn>>>,
    /// 猜错控制码（按 [`limiter_key`]）
    failures: Limiter,
    /// 批准了的连接请求（按 [`limiter_key`] 和控制码）
    connects: Limiter<(std::net::IpAddr, u32)>,
    /// 新分配的控制码（按 [`limits::registration_key`]）
    new_codes: Limiter,
    /// 每个来源（[`limiter_key`]）现在有几条连接
    conns: Ranked<HashMap<std::net::IpAddr, usize>>,
    next_conn: AtomicU64,
    /// 启动以来中心本机文件流一共转发了多少字节（见 [`relay`]）
    file_bytes: Arc<AtomicU64>,
    /// 启动以来中心本机中转流量总字节数
    relay_bytes: Arc<AtomicU64>,
    bandwidth: Arc<BandwidthTracker>,
    cluster_bandwidth: Arc<BandwidthTracker>,
    nodes: Arc<NodeManager>,
    store: Arc<Store>,
    settings: Arc<RuntimeSettings>,
    started_at: Instant,
    cert_fingerprint: String,
}

/// 服务器现在的状况（[`Broker::stats`]）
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
    pub controller_user_id: Option<String>,
    pub controller_username: Option<String>,
    pub controller_name: String,
    pub controller_ip: String,
    pub same_account: bool,
    pub guest_throttled: bool,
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

    /// 周期性清理过期数据与采样实时带宽。
    pub async fn janitor(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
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

    /// 等绑定表落盘（在任何 broker 锁之外等）。超时记日志，按内存里的状态继续
    async fn persisted(&self, barrier: Barrier) {
        if !barrier.wait(PERSIST_WAIT).await {
            warn!(
                "control code database: still not written after {} s, carrying on without waiting \
                 (the change already applies, and is still being written)",
                PERSIST_WAIT.as_secs()
            );
        }
    }

    /// 等到现在为止的绑定变化都落盘（退出时调用）
    pub async fn flush_bindings(&self) {
        let barrier = self.bindings.lock().barrier();
        self.persisted(barrier).await;
    }

    /// 服务器现在的状况（定时记进日志）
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

    /// 启动以来文件流（剪贴板里的文件）一共经中转转发了多少字节
    pub fn relayed_file_bytes(&self) -> u64 {
        self.file_bytes.load(Ordering::Relaxed)
    }

    pub fn relay_total_bytes(&self) -> u64 {
        self.relay_bytes.load(Ordering::Relaxed)
    }

    #[allow(dead_code)]
    pub fn bandwidth_snapshot(&self) -> (u64, Vec<BandwidthPoint>) {
        self.bandwidth.snapshot()
    }

    pub fn cluster_bandwidth_snapshot(&self) -> (u64, Vec<BandwidthPoint>) {
        let (center_bps, _) = self.bandwidth.snapshot();
        let (edge_bps, _, _, _) = self.nodes.aggregate_runtime_stats();
        let (_, history) = self.cluster_bandwidth.snapshot();
        (center_bps.saturating_add(edge_bps), history)
    }

    pub async fn handle_incoming(self: Arc<Self>, incoming: quinn::Incoming) {
        let peer = incoming.remote_address();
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
        // 握手完成之后才算（地址已经验证过，伪造源地址占不了别人的名额）
        let Some(_slot) = self.admit(limiter_key(peer.ip())) else {
            info!(%peer, "too many connections from this network, refusing");
            conn.close(
                VarInt::from_u32(close::TOO_MANY_CONNECTIONS),
                b"too many connections from this network",
            );
            return;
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
            // 等 Hello 被确认送达再关闭，不靠固定延时。
            let _ = timeout(HANDSHAKE_TIMEOUT, send.stopped()).await;
            return Ok(());
        }
        anyhow::ensure!(role.is_known(), "unknown role {role:?}");
        for field in [&mut name, &mut os] {
            if let Some((end, _)) = field.char_indices().nth(64) {
                field.truncate(end);
            }
        }

        // 在任意 broker 锁之外异步验证凭证（若无效则静默退化为游客）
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

        let hello = ServerHello::new(self.settings.file_limit())
            .with_api_url(self.settings.public_api_url())
            .with_account(account_info)
            .with_relay_nodes(self.nodes.healthy_summaries());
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

        // 被控端注册到的控制码：断开时按它直接找到自己的登记，不用遍历所有被控端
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
        if let Some(code) = host_code {
            self.unregister(conn_id, code);
        }
        info!(%peer, conn_id, ?role, "client disconnected");
        res
    }
}
