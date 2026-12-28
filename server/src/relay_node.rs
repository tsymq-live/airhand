use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airhand_link::wire::{read_msg, write_msg};
use airhand_proto::debug::RelaySessionDebug;
use airhand_proto::files::{self, reset};
use airhand_proto::relay::{RelayAuth, RelayReady};
use airhand_proto::{
    MAX_FILE_STREAMS, MAX_FRAME_STREAMS, MAX_SIGNAL_MSG, RELAY_ALPN, Role, SessionHeader,
    SessionLane, datagram,
};
use anyhow::{Context, Result, anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use quinn::crypto::rustls::QuicServerConfig;
use quinn::{RecvStream, ServerConfig, VarInt};
use rustls::DigitallySignedStruct;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{Connector, connect_async_tls_with_config};
use tracing::{debug, info, warn};

use crate::broker::debug::{canonical_addr, quic_link_stats};
use crate::broker::relay::{Budget, Meter, pipe, reject, reject_with};
use crate::broker::throttle::{BandwidthTracker, SessionThrottle};
use crate::nodes::{CenterToEdge, EdgeSessionStats, EdgeToCenter};
use crate::probe_mux;
use crate::store::now_secs;
use crate::ticket::TicketVerifier;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const PAIR_WAIT_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_EDGE_CONNS_PER_IP: usize = 128;
const MAX_EDGE_CONNS_TOTAL: usize = 8192;
const MAX_EDGE_ACTIVE_SESSIONS: usize = 4096;
const MAX_EDGE_PENDING_PEERS: usize = 2048;
const MAX_SPENT_TICKETS: usize = 50_000;

pub struct RelayNodeConfig {
    pub listen: SocketAddr,
    pub public_addr: String,
    pub control_url: String,
    pub control_fp: Option<[u8; 32]>,
    pub node_token: String,
    pub region_hint: String,
    pub cert_chain: Vec<CertificateDer<'static>>,
    pub cert_key: PrivateKeyDer<'static>,
    pub cert_fp: String,
}

pub struct RelayNodeHandle {
    pub local_addr: SocketAddr,
    pub cert_fp: String,
    pub shutdown: watch::Sender<bool>,
    pub join: JoinHandle<()>,
}

pub fn parse_cert_fp_hex(s: &str) -> Result<Option<[u8; 32]>> {
    if let Some(c) = s
        .chars()
        .find(|c| !c.is_ascii_hexdigit() && *c != ':' && !c.is_ascii_whitespace())
    {
        bail!("certificate fingerprint contains invalid character {c:?}");
    }
    let hex: Vec<u8> = s.bytes().filter(u8::is_ascii_hexdigit).collect();
    if hex.is_empty() {
        return Ok(None);
    }
    if hex.len() != 64 {
        bail!(
            "certificate fingerprint must be 64 hex digits, got {}",
            hex.len()
        );
    }
    let mut out = [0u8; 32];
    for (b, pair) in out.iter_mut().zip(hex.chunks(2)) {
        *b = u8::from_str_radix(std::str::from_utf8(pair)?, 16)?;
    }
    Ok(Some(out))
}

fn relay_quic_server_config(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<ServerConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .context("relay certificate and private key don't match")?;
    tls.alpn_protocols = vec![RELAY_ALPN.to_vec()];
    tls.max_early_data_size = 0;

    let mut cfg = ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls)?));
    cfg.transport_config(Arc::new(crate::transport_config()));
    Ok(cfg)
}

#[derive(Debug)]
struct RelayControlFpVerifier {
    provider: Arc<CryptoProvider>,
    pin: [u8; 32],
}

impl ServerCertVerifier for RelayControlFpVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let got: [u8; 32] = Sha256::digest(end_entity.as_ref()).into();
        if got == self.pin {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "control server certificate fingerprint mismatch".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn build_ws_tls_config(pin: Option<[u8; 32]>) -> Result<rustls::ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    match pin {
        Some(fp) => Ok(
            rustls::ClientConfig::builder_with_provider(provider.clone())
                .with_protocol_versions(&[&rustls::version::TLS13])?
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(RelayControlFpVerifier {
                    provider,
                    pin: fp,
                }))
                .with_no_client_auth(),
        ),
        None => {
            let roots = rustls::RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            Ok(rustls::ClientConfig::builder_with_provider(provider)
                .with_protocol_versions(&[&rustls::version::TLS13])?
                .with_root_certificates(roots)
                .with_no_client_auth())
        }
    }
}

fn control_ws_url(control_url: &str) -> String {
    let base = control_url.trim().trim_end_matches('/');
    let ws_base = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        format!("wss://{base}")
    };
    format!("{ws_base}/api/internal/nodes/connect")
}

fn edge_limiter_key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V4(v4) => IpAddr::V4(v4),
        IpAddr::V6(v6) => {
            let masked = u128::from_be_bytes(v6.octets()) & (!0u128 << 64);
            IpAddr::V6(Ipv6Addr::from(masked))
        }
    }
}

#[derive(Default)]
struct EdgeConnCounts {
    total: usize,
    by_ip: HashMap<IpAddr, usize>,
}

struct EdgeConnSlot {
    key: IpAddr,
    counts: Arc<Mutex<EdgeConnCounts>>,
}

impl Drop for EdgeConnSlot {
    fn drop(&mut self) {
        let mut g = self.counts.lock().unwrap();
        g.total = g.total.saturating_sub(1);
        if let Some(c) = g.by_ip.get_mut(&self.key) {
            if *c <= 1 {
                g.by_ip.remove(&self.key);
            } else {
                *c -= 1;
            }
        }
    }
}

struct PendingPeer {
    role: Role,
    conn_id: u64,
    conn: quinn::Connection,
    ready_tx: oneshot::Sender<RelayReady>,
    max_relay_kbps: Option<u64>,
    file_limit: Option<u64>,
}

struct EdgeSession {
    host: (u64, quinn::Connection),
    ctrl: (u64, quinn::Connection),
    file_limit: Option<u64>,
    throttle: Option<Arc<SessionThrottle>>,
    control_throttle: Option<Arc<SessionThrottle>>,
    throttle_kbps: Option<u64>,
    created: Instant,
    started_at_unix: i64,
    opened: [u8; 2],
    frames: [u16; 2],
    files: [u16; 2],
    file_bytes: Arc<AtomicU64>,
    relay_bytes: Arc<AtomicU64>,
    prev_relay_bytes: AtomicU64,
    current_bps: AtomicU64,
    last_video_ms: Arc<AtomicU64>,
    ended: watch::Sender<bool>,
}

#[derive(Default)]
struct EdgeSessionTables {
    pending: HashMap<u64, PendingPeer>,
    active: HashMap<u64, EdgeSession>,
    spent_tickets: HashMap<[u8; 32], i64>,
    spent_roles: HashMap<(u64, u8), i64>,
}

const CONTROL_BIT: u8 = 1 << SessionLane::Control.number();

impl EdgeSession {
    fn started(&self) -> bool {
        self.opened.iter().all(|o| o & CONTROL_BIT != 0)
    }

    fn peer_of(&self, conn_id: u64) -> Option<&quinn::Connection> {
        if conn_id == self.host.0 {
            Some(&self.ctrl.1)
        } else if conn_id == self.ctrl.0 {
            Some(&self.host.1)
        } else {
            None
        }
    }

    fn path_mode(&self) -> &'static str {
        if !self.started() {
            return "starting";
        }
        let last = self.last_video_ms.load(Ordering::Relaxed);
        if last == u64::MAX {
            return "direct";
        }
        let now_rel = self.created.elapsed().as_millis() as u64;
        if now_rel.saturating_sub(last) <= 5_000 {
            "relayed"
        } else {
            "direct"
        }
    }
}

struct EdgeRuntime {
    node_id: Mutex<Option<String>>,
    public_addr: Mutex<String>,
    admitting: AtomicBool,
    draining: AtomicBool,
    verifier: TicketVerifier,
    next_conn: AtomicU64,
    conns: Arc<Mutex<EdgeConnCounts>>,
    tables: Mutex<EdgeSessionTables>,
    relay_bytes: Arc<AtomicU64>,
    file_bytes: Arc<AtomicU64>,
    bandwidth: Arc<BandwidthTracker>,
    event_tx: mpsc::Sender<EdgeToCenter>,
    heartbeat_notify: Notify,
}

impl EdgeRuntime {
    fn new(event_tx: mpsc::Sender<EdgeToCenter>) -> Arc<Self> {
        Arc::new(Self {
            node_id: Mutex::new(None),
            public_addr: Mutex::new(String::new()),
            admitting: AtomicBool::new(false),
            draining: AtomicBool::new(false),
            verifier: TicketVerifier::default(),
            next_conn: AtomicU64::new(1),
            conns: Arc::default(),
            tables: Mutex::default(),
            relay_bytes: Arc::default(),
            file_bytes: Arc::default(),
            bandwidth: Arc::default(),
            event_tx,
            heartbeat_notify: Notify::new(),
        })
    }

    fn admit_conn(&self, peer_ip: IpAddr) -> Option<EdgeConnSlot> {
        let key = edge_limiter_key(peer_ip);
        let mut g = self.conns.lock().unwrap();
        let per_ip = g.by_ip.get(&key).copied().unwrap_or(0);
        if g.total >= MAX_EDGE_CONNS_TOTAL || per_ip >= MAX_EDGE_CONNS_PER_IP {
            return None;
        }
        g.total += 1;
        g.by_ip.insert(key, per_ip + 1);
        Some(EdgeConnSlot {
            key,
            counts: self.conns.clone(),
        })
    }

    fn session_debug(&self, session_id: u64) -> Option<RelaySessionDebug> {
        let node_id = self.node_id.lock().unwrap().clone().unwrap_or_default();
        let public_addr = self.public_addr.lock().unwrap().clone();
        let tables = self.tables.lock().unwrap();
        let s = tables.active.get(&session_id)?;
        let now_rel = s.created.elapsed().as_millis() as u64;
        let last = s.last_video_ms.load(Ordering::Relaxed);
        let last_video_ago_ms = (last != u64::MAX).then(|| now_rel.saturating_sub(last));
        Some(RelaySessionDebug {
            node_id,
            node_name: String::new(),
            region: String::new(),
            public_addr,
            is_edge: true,
            path_mode: s.path_mode().to_string(),
            duration_secs: s.created.elapsed().as_secs(),
            relay_bytes: s.relay_bytes.load(Ordering::Relaxed),
            file_bytes: s.file_bytes.load(Ordering::Relaxed),
            current_bps: s.current_bps.load(Ordering::Relaxed),
            host_addr: Some(canonical_addr(s.host.1.remote_address())),
            ctrl_addr: Some(canonical_addr(s.ctrl.1.remote_address())),
            host_quic: Some(quic_link_stats(&s.host.1)),
            ctrl_quic: Some(quic_link_stats(&s.ctrl.1)),
            host_open_frame_streams: s.frames[0],
            ctrl_open_frame_streams: s.frames[1],
            host_open_file_streams: s.files[0],
            ctrl_open_file_streams: s.files[1],
            guest_throttled: s.throttle.is_some(),
            throttle_kbps: s.throttle_kbps,
            last_video_ago_ms,
        })
    }

    fn tick_1s(&self) {
        self.bandwidth.tick_1s();
        let now = now_secs();
        let mut tables = self.tables.lock().unwrap();
        tables.spent_tickets.retain(|_, exp| *exp >= now);
        tables.spent_roles.retain(|_, exp| *exp >= now);
        for s in tables.active.values() {
            let total = s.relay_bytes.load(Ordering::Relaxed);
            let prev = s.prev_relay_bytes.swap(total, Ordering::Relaxed);
            s.current_bps
                .store(total.saturating_sub(prev), Ordering::Relaxed);
        }
    }

    fn heartbeat_msg(&self) -> EdgeToCenter {
        let tables = self.tables.lock().unwrap();
        let sessions: Vec<EdgeSessionStats> = tables
            .active
            .iter()
            .map(|(&id, s)| EdgeSessionStats {
                session_id: format!("{id:016x}"),
                relay_bytes: s.relay_bytes.load(Ordering::Relaxed),
                file_bytes: s.file_bytes.load(Ordering::Relaxed),
                current_bps: s.current_bps.load(Ordering::Relaxed),
                path_mode: s.path_mode().to_string(),
            })
            .collect();
        let (current_bps, _) = self.bandwidth.snapshot();
        EdgeToCenter::NodeHeartbeat {
            active_sessions: sessions.len(),
            current_bps,
            relay_total_bytes: self.relay_bytes.load(Ordering::Relaxed),
            file_total_bytes: self.file_bytes.load(Ordering::Relaxed),
            sessions,
        }
    }

    fn end_session(&self, session_id: u64, reason: &str) {
        let removed = self.tables.lock().unwrap().active.remove(&session_id);
        let Some(s) = removed else { return };
        s.ended.send_replace(true);
        let close_reason = reason.as_bytes();
        s.host.1.close(VarInt::from_u32(0), close_reason);
        s.ctrl.1.close(VarInt::from_u32(0), close_reason);
        let relay_bytes = s.relay_bytes.load(Ordering::Relaxed);
        let file_bytes = s.file_bytes.load(Ordering::Relaxed);
        let msg = EdgeToCenter::SessionEnded {
            session_id: format!("{session_id:016x}"),
            relay_bytes,
            file_bytes,
            started_at: s.started_at_unix,
            ended_at: now_secs(),
            end_reason: reason.to_string(),
        };
        let _ = self.event_tx.try_send(msg);
        self.heartbeat_notify.notify_one();
    }

    fn end_all_sessions(&self, reason: &str) {
        let (ids, pendings) = {
            let mut tables = self.tables.lock().unwrap();
            let ids: Vec<u64> = tables.active.keys().copied().collect();
            let pendings: Vec<PendingPeer> = tables.pending.drain().map(|(_, p)| p).collect();
            (ids, pendings)
        };
        for id in ids {
            self.end_session(id, reason);
        }
        for p in pendings {
            let _ = p.ready_tx.send(RelayReady {
                ok: false,
                reason: Some(reason.to_string()),
            });
            p.conn.close(VarInt::from_u32(0), reason.as_bytes());
        }
    }

    async fn handle_incoming(self: Arc<Self>, incoming: quinn::Incoming) {
        let peer = incoming.remote_address();
        let Some(_slot) = self.admit_conn(peer.ip()) else {
            debug!(%peer, "edge connection rejected: limit reached");
            incoming.refuse();
            return;
        };
        let conn = match timeout(HANDSHAKE_TIMEOUT, incoming).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                debug!(%peer, "edge QUIC handshake failed: {e}");
                return;
            }
            Err(_) => return,
        };
        let conn_id = self.next_conn.fetch_add(1, Ordering::Relaxed);

        let (mut send, mut recv) = match timeout(Duration::from_secs(4), conn.accept_bi()).await {
            Ok(Ok(pair)) => pair,
            _ => {
                conn.close(VarInt::from_u32(1), b"missing auth stream");
                return;
            }
        };

        let mut buf = Vec::new();
        let auth = match timeout(
            Duration::from_secs(4),
            read_msg::<_, RelayAuth>(&mut recv, MAX_SIGNAL_MSG, &mut buf),
        )
        .await
        {
            Ok(Ok(Some(a))) => a,
            _ => {
                conn.close(VarInt::from_u32(1), b"invalid auth frame");
                return;
            }
        };

        let expected_node_id = if self.admitting.load(Ordering::Acquire) {
            self.node_id.lock().unwrap().clone()
        } else {
            None
        };
        let Some(node_id) = expected_node_id else {
            let _ = write_msg(
                &mut send,
                &RelayReady {
                    ok: false,
                    reason: Some("edge node is not accepting sessions".into()),
                },
            )
            .await;
            let _ = send.finish();
            conn.close(VarInt::from_u32(2), b"not admitting");
            return;
        };

        let now = now_secs();
        let payload = match self.verifier.verify(&auth.ticket, &node_id, now) {
            Ok(p) => p,
            Err(e) => {
                let _ = write_msg(
                    &mut send,
                    &RelayReady {
                        ok: false,
                        reason: Some(e.to_string()),
                    },
                )
                .await;
                let _ = send.finish();
                conn.close(VarInt::from_u32(2), b"unauthorized");
                return;
            }
        };

        if self.draining.load(Ordering::Acquire) {
            let _ = write_msg(
                &mut send,
                &RelayReady {
                    ok: false,
                    reason: Some("relay node is draining".into()),
                },
            )
            .await;
            let _ = send.finish();
            conn.close(VarInt::from_u32(2), b"draining");
            return;
        }

        if payload.max_relay_kbps == Some(0) {
            let _ = write_msg(
                &mut send,
                &RelayReady {
                    ok: false,
                    reason: Some("guest relay disabled".into()),
                },
            )
            .await;
            let _ = send.finish();
            conn.close(VarInt::from_u32(2), b"guest disabled");
            return;
        }

        enum PairAction {
            NotAdmitting,
            TicketReplayed,
            AlreadyActive,
            DuplicateRole,
            Overloaded,
            Paired {
                ended_rx: watch::Receiver<bool>,
                tasks: [JoinHandle<()>; 4],
            },
            Queued,
        }

        let ticket_hash: [u8; 32] = Sha256::digest(&auth.ticket).into();
        let role_num = match payload.role {
            Role::Host => 0u8,
            Role::Controller => 1u8,
            Role::Unknown(_) => 2u8,
        };
        let role_key = (payload.session_id, role_num);
        let session_id = payload.session_id;
        let (tx_ready, rx_ready) = oneshot::channel();
        let action = {
            let mut tables = self.tables.lock().unwrap();
            tables.spent_tickets.retain(|_, exp| *exp >= now);
            tables.spent_roles.retain(|_, exp| *exp >= now);
            if !self.admitting.load(Ordering::Acquire) {
                PairAction::NotAdmitting
            } else if tables.spent_tickets.contains_key(&ticket_hash)
                || tables.spent_roles.contains_key(&role_key)
            {
                PairAction::TicketReplayed
            } else if tables.active.contains_key(&session_id) {
                PairAction::AlreadyActive
            } else if let Some(existing) = tables.pending.get(&session_id) {
                if existing.role == payload.role {
                    PairAction::DuplicateRole
                } else if tables.active.len() >= MAX_EDGE_ACTIVE_SESSIONS {
                    PairAction::Overloaded
                } else {
                    if tables.spent_tickets.len() >= MAX_SPENT_TICKETS {
                        tables.spent_tickets.clear();
                    }
                    if tables.spent_roles.len() >= MAX_SPENT_TICKETS {
                        tables.spent_roles.clear();
                    }
                    tables.spent_tickets.insert(ticket_hash, payload.exp_unix);
                    tables.spent_roles.insert(role_key, payload.exp_unix);
                    let other = tables.pending.remove(&session_id).expect("checked");
                    let (host, ctrl) = match (other.role, payload.role) {
                        (Role::Host, Role::Controller) => {
                            ((other.conn_id, other.conn.clone()), (conn_id, conn.clone()))
                        }
                        (Role::Controller, Role::Host) => {
                            ((conn_id, conn.clone()), (other.conn_id, other.conn.clone()))
                        }
                        _ => unreachable!(),
                    };
                    let eff_kbps = other.max_relay_kbps.or(payload.max_relay_kbps);
                    let throttle = eff_kbps.map(|kbps| {
                        Arc::new(SessionThrottle::new(Arc::new(AtomicU64::new(kbps))))
                    });
                    let control_throttle = eff_kbps.map(|kbps| {
                        Arc::new(SessionThrottle::new_control(Arc::new(AtomicU64::new(kbps))))
                    });
                    let file_limit = match (other.file_limit, payload.file_limit) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    };
                    let session = EdgeSession {
                        host: host.clone(),
                        ctrl: ctrl.clone(),
                        file_limit,
                        throttle,
                        control_throttle,
                        throttle_kbps: eff_kbps,
                        created: Instant::now(),
                        started_at_unix: now_secs(),
                        opened: [0; 2],
                        frames: [0; 2],
                        files: [0; 2],
                        file_bytes: Arc::default(),
                        relay_bytes: Arc::default(),
                        prev_relay_bytes: AtomicU64::default(),
                        current_bps: AtomicU64::default(),
                        last_video_ms: Arc::new(AtomicU64::new(u64::MAX)),
                        ended: watch::Sender::new(false),
                    };
                    let ended_rx = session.ended.subscribe();
                    tables.active.insert(session_id, session);
                    drop(tables);

                    info!(session_id, %node_id, "edge session paired");
                    let tasks = [
                        tokio::spawn(self.clone().accept_lanes(host.1.clone(), host.0, Role::Host)),
                        tokio::spawn(self.clone().relay_datagrams(host.1.clone(), host.0)),
                        tokio::spawn(
                            self.clone()
                                .accept_lanes(ctrl.1.clone(), ctrl.0, Role::Controller),
                        ),
                        tokio::spawn(self.clone().relay_datagrams(ctrl.1.clone(), ctrl.0)),
                    ];

                    let _ = other.ready_tx.send(RelayReady {
                        ok: true,
                        reason: None,
                    });
                    PairAction::Paired { ended_rx, tasks }
                }
            } else if tables.pending.len() >= MAX_EDGE_PENDING_PEERS
                || tables.active.len() >= MAX_EDGE_ACTIVE_SESSIONS
            {
                PairAction::Overloaded
            } else {
                if tables.spent_tickets.len() >= MAX_SPENT_TICKETS {
                    tables.spent_tickets.clear();
                }
                if tables.spent_roles.len() >= MAX_SPENT_TICKETS {
                    tables.spent_roles.clear();
                }
                tables.spent_tickets.insert(ticket_hash, payload.exp_unix);
                tables.spent_roles.insert(role_key, payload.exp_unix);
                tables.pending.insert(
                    session_id,
                    PendingPeer {
                        role: payload.role,
                        conn_id,
                        conn: conn.clone(),
                        ready_tx: tx_ready,
                        max_relay_kbps: payload.max_relay_kbps,
                        file_limit: payload.file_limit,
                    },
                );
                PairAction::Queued
            }
        };

        let paired = match action {
            PairAction::NotAdmitting => {
                let _ = write_msg(
                    &mut send,
                    &RelayReady {
                        ok: false,
                        reason: Some("edge node is not accepting sessions".into()),
                    },
                )
                .await;
                let _ = send.finish();
                conn.close(VarInt::from_u32(2), b"not admitting");
                return;
            }
            PairAction::TicketReplayed => {
                let _ = write_msg(
                    &mut send,
                    &RelayReady {
                        ok: false,
                        reason: Some("relay ticket already used".into()),
                    },
                )
                .await;
                let _ = send.finish();
                conn.close(VarInt::from_u32(2), b"replayed ticket");
                return;
            }
            PairAction::AlreadyActive => {
                let _ = write_msg(
                    &mut send,
                    &RelayReady {
                        ok: false,
                        reason: Some("session already active".into()),
                    },
                )
                .await;
                let _ = send.finish();
                conn.close(VarInt::from_u32(2), b"already active");
                return;
            }
            PairAction::DuplicateRole => {
                let _ = write_msg(
                    &mut send,
                    &RelayReady {
                        ok: false,
                        reason: Some("duplicate peer role".into()),
                    },
                )
                .await;
                let _ = send.finish();
                conn.close(VarInt::from_u32(2), b"duplicate role");
                return;
            }
            PairAction::Overloaded => {
                let _ = write_msg(
                    &mut send,
                    &RelayReady {
                        ok: false,
                        reason: Some("edge node session capacity reached".into()),
                    },
                )
                .await;
                let _ = send.finish();
                conn.close(VarInt::from_u32(2), b"overloaded");
                return;
            }
            PairAction::Paired { ended_rx, tasks } => Some((ended_rx, tasks)),
            PairAction::Queued => None,
        };

        if let Some((mut ended_rx, tasks)) = paired {
            let _ = write_msg(
                &mut send,
                &RelayReady {
                    ok: true,
                    reason: None,
                },
            )
            .await;
            let _ = send.finish();
            self.heartbeat_notify.notify_one();

            let (host_conn, ctrl_conn) = {
                let tables = self.tables.lock().unwrap();
                match tables.active.get(&session_id) {
                    Some(s) => (s.host.1.clone(), s.ctrl.1.clone()),
                    None => {
                        for t in &tasks {
                            t.abort();
                        }
                        return;
                    }
                }
            };
            tokio::select! {
                _ = ended_rx.wait_for(|v| *v) => {}
                _ = host_conn.closed() => self.end_session(session_id, "closed"),
                _ = ctrl_conn.closed() => self.end_session(session_id, "closed"),
            }
            for t in &tasks {
                t.abort();
            }
            return;
        }

        tokio::select! {
            res = timeout(PAIR_WAIT_TIMEOUT, rx_ready) => {
                match res {
                    Ok(Ok(ready)) => {
                        let ok = ready.ok;
                        let _ = write_msg(&mut send, &ready).await;
                        let _ = send.finish();
                        if !ok {
                            conn.close(VarInt::from_u32(3), b"pair failed");
                        }
                    }
                    _ => {
                        let removed = {
                            let mut tables = self.tables.lock().unwrap();
                            if tables.pending.get(&session_id).is_some_and(|p| p.conn_id == conn_id) {
                                tables.pending.remove(&session_id)
                            } else {
                                None
                            }
                        };
                        if removed.is_some() {
                            let _ = write_msg(
                                &mut send,
                                &RelayReady {
                                    ok: false,
                                    reason: Some("peer did not arrive in time".into()),
                                },
                            )
                            .await;
                            let _ = send.finish();
                            conn.close(VarInt::from_u32(4), b"peer timeout");
                        }
                    }
                }
            }
            _ = conn.closed() => {
                let mut tables = self.tables.lock().unwrap();
                if tables.pending.get(&session_id).is_some_and(|p| p.conn_id == conn_id) {
                    tables.pending.remove(&session_id);
                }
            }
        }
    }

    async fn relay_datagrams(self: Arc<Self>, conn: quinn::Connection, conn_id: u64) {
        type PeerEntry = (
            quinn::Connection,
            watch::Receiver<bool>,
            Option<Arc<SessionThrottle>>,
            Option<Arc<SessionThrottle>>,
            Arc<AtomicU64>,
        );
        let mut peers: HashMap<u64, PeerEntry> = HashMap::new();
        let live = |ended: &watch::Receiver<bool>| matches!(ended.has_changed(), Ok(false));
        while let Ok(d) = conn.read_datagram().await {
            let Some(session_id) = datagram::session(&d) else {
                continue;
            };
            let Some(kind) = datagram::kind(&d) else {
                continue;
            };
            if !matches!(kind, datagram::AUDIO | datagram::CONTROL) {
                continue;
            }
            let entry = if let Some(entry) = peers.get(&session_id).filter(|e| live(&e.1)) {
                entry
            } else {
                peers.retain(|_, (_, ended, _, _, _)| live(ended));
                let found = self.tables.lock().unwrap().active.get(&session_id).and_then(|s| {
                    let to = s.peer_of(conn_id)?.clone();
                    Some((
                        to,
                        s.ended.subscribe(),
                        s.throttle.clone(),
                        s.control_throttle.clone(),
                        s.relay_bytes.clone(),
                    ))
                });
                let Some(entry) = found else {
                    continue;
                };
                peers.entry(session_id).or_insert(entry)
            };
            let (to, _ended, throttle, control_throttle, sess_bytes) = entry;
            match kind {
                datagram::AUDIO => {
                    if let Some(t) = throttle
                        && !t.try_consume_datagram(d.len())
                    {
                        continue;
                    }
                }
                datagram::CONTROL => {
                    if let Some(t) = control_throttle
                        && !t.try_consume_datagram(d.len())
                    {
                        continue;
                    }
                }
                _ => continue,
            }
            let len = d.len();
            if to.send_datagram(d).is_ok() {
                sess_bytes.fetch_add(len as u64, Ordering::Relaxed);
                self.relay_bytes.fetch_add(len as u64, Ordering::Relaxed);
                self.bandwidth.record(len);
            }
        }
    }

    async fn accept_lanes(self: Arc<Self>, conn: quinn::Connection, conn_id: u64, role: Role) {
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                stream = conn.accept_uni() => {
                    let Ok(recv) = stream else { break };
                    let me = self.clone();
                    tasks.spawn(async move {
                        if let Err(e) = me.forward(conn_id, role, recv).await {
                            debug!(conn_id, "edge session lane rejected: {e:#}");
                        }
                    });
                }
                Some(_) = tasks.join_next() => {}
            }
        }
    }

    async fn forward(
        self: Arc<Self>,
        conn_id: u64,
        role: Role,
        mut recv: RecvStream,
    ) -> Result<()> {
        let mut hdr = [0u8; SessionHeader::LEN];
        timeout(HANDSHAKE_TIMEOUT, recv.read_exact(&mut hdr))
            .await
            .context("timed out reading edge session header")??;
        let Some(h) = SessionHeader::decode(&hdr) else {
            reject(recv);
            bail!("invalid edge session header");
        };
        let session_id = h.session_id;
        let lane = h.lane;
        let file = lane == SessionLane::File;
        let is_video = matches!(lane, SessionLane::Video(_));
        let found = {
            let mut tables = self.tables.lock().unwrap();
            tables.active.get_mut(&session_id).and_then(|s| {
                let side = match role {
                    Role::Host if s.host.0 == conn_id => 0,
                    Role::Controller if s.ctrl.0 == conn_id => 1,
                    _ => return None,
                };
                if file && s.file_limit == Some(0) {
                    return Some(Err("file_disabled"));
                }
                if file {
                    if s.files[side] >= MAX_FILE_STREAMS {
                        return Some(Err("too many file streams are open"));
                    }
                    s.files[side] += 1;
                } else if is_video {
                    if s.frames[side] >= MAX_FRAME_STREAMS {
                        return Some(Err("too many frame streams are open"));
                    }
                    s.frames[side] += 1;
                } else {
                    let bit = 1 << lane.number();
                    if s.opened[side] & bit != 0 {
                        return Some(Err("the lane was opened twice"));
                    }
                    s.opened[side] |= bit;
                }
                let peer = s.peer_of(conn_id).expect("paired peer").clone();
                let budget = file.then(|| Budget {
                    left: s.file_limit.map(files::wire_size),
                    counted: [s.file_bytes.clone(), self.file_bytes.clone()],
                });
                let throttle = if lane == SessionLane::Control {
                    s.control_throttle.clone()
                } else {
                    s.throttle.clone()
                };
                let meter = Meter {
                    session_bytes: s.relay_bytes.clone(),
                    global_bytes: self.relay_bytes.clone(),
                    bandwidth: self.bandwidth.clone(),
                    video_tick: is_video.then(|| (s.created, s.last_video_ms.clone())),
                    throttle,
                };
                Some(Ok((peer, s.ended.subscribe(), side, budget, meter)))
            })
        };
        let (peer, ended, side, budget, meter) = match found {
            Some(Ok(found)) => found,
            Some(Err("file_disabled")) => {
                reject_with(recv, reset::RELAY_LIMIT);
                bail!("edge session doesn't allow relayed files");
            }
            Some(Err(why)) => {
                reject(recv);
                bail!("edge session lane {lane:?} rejected: {why}");
            }
            None => {
                reject(recv);
                bail!("no such edge session {session_id}");
            }
        };
        let open = async {
            let mut send = peer.open_uni().await?;
            send.set_priority(lane.priority())?;
            send.write_all(&h.encode()).await?;
            anyhow::Ok(send)
        };
        let piped = match timeout(HANDSHAKE_TIMEOUT, open).await {
            Ok(Ok(send)) => {
                pipe(recv, send, ended, budget, meter, lane != SessionLane::Control).await;
                Ok(())
            }
            r => {
                reject(recv);
                Err(anyhow!("can't open lane on peer conn: {r:?}"))
            }
        };
        match lane {
            SessionLane::Video(_) | SessionLane::File => {
                if let Some(s) = self.tables.lock().unwrap().active.get_mut(&session_id) {
                    let n = if file {
                        &mut s.files[side]
                    } else {
                        &mut s.frames[side]
                    };
                    *n = n.saturating_sub(1);
                }
            }
            SessionLane::Control => self.end_session(session_id, "closed"),
            SessionLane::Bulk | SessionLane::PortForward => {}
        }
        piped
    }
}

async fn ws_control_loop(
    runtime: Arc<EdgeRuntime>,
    cfg: RelayNodeConfig,
    mut event_rx: mpsc::Receiver<EdgeToCenter>,
    mut shutdown: watch::Receiver<bool>,
) {
    let ws_url = control_ws_url(&cfg.control_url);
    let tls_cfg = match build_ws_tls_config(cfg.control_fp) {
        Ok(c) => Arc::new(c),
        Err(e) => {
            warn!("failed to build edge WSS TLS config: {e:#}");
            return;
        }
    };
    let mut backoff = Duration::from_secs(1);

    loop {
        if *shutdown.borrow() {
            break;
        }
        let mut req = match ws_url.as_str().into_client_request() {
            Ok(r) => r,
            Err(e) => {
                warn!(%ws_url, "invalid control WSS URL: {e}");
                break;
            }
        };
        match format!("Bearer {}", cfg.node_token).parse() {
            Ok(val) => {
                req.headers_mut().insert("Authorization", val);
            }
            Err(e) => {
                warn!("invalid AIRHAND_NODE_TOKEN header: {e}");
                break;
            }
        }

        let conn_res = timeout(
            Duration::from_secs(10),
            connect_async_tls_with_config(
                req,
                None,
                false,
                Some(Connector::Rustls(tls_cfg.clone())),
            ),
        )
        .await;

        let (mut ws_stream, _) = match conn_res {
            Ok(Ok(ok)) => ok,
            Ok(Err(e)) => {
                warn!(%ws_url, "failed to connect control WSS: {e}");
                tokio::select! {
                    _ = tokio::time::sleep(backoff) => {}
                    _ = shutdown.wait_for(|v| *v) => break,
                }
                backoff = (backoff * 2).min(Duration::from_secs(15));
                continue;
            }
            Err(_) => {
                warn!(%ws_url, "timed out connecting control WSS");
                tokio::select! {
                    _ = tokio::time::sleep(backoff) => {}
                    _ = shutdown.wait_for(|v| *v) => break,
                }
                backoff = (backoff * 2).min(Duration::from_secs(15));
                continue;
            }
        };

        backoff = Duration::from_secs(1);
        let hello = EdgeToCenter::NodeHello {
            public_addr: cfg.public_addr.clone(),
            cert_fp: cfg.cert_fp.clone(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            region_hint: cfg.region_hint.clone(),
        };
        let hello_json = serde_json::to_string(&hello).unwrap();
        if ws_stream
            .send(WsMessage::Text(hello_json.into()))
            .await
            .is_err()
        {
            continue;
        }

        let welcome = match timeout(Duration::from_secs(10), ws_stream.next()).await {
            Ok(Some(Ok(WsMessage::Text(txt)))) => serde_json::from_str::<CenterToEdge>(&txt).ok(),
            _ => None,
        };
        let hb_secs = match welcome {
            Some(CenterToEdge::NodeWelcome {
                node_id,
                ticket_public_keys,
                draining,
                heartbeat_interval_secs,
            }) => {
                if let Err(e) = runtime.verifier.set_public_keys_hex(&ticket_public_keys) {
                    warn!("invalid ticket_public_keys from center: {e:#}");
                    continue;
                }
                *runtime.node_id.lock().unwrap() = Some(node_id.clone());
                *runtime.public_addr.lock().unwrap() = cfg.public_addr.clone();
                runtime.draining.store(draining, Ordering::Release);
                runtime.admitting.store(true, Ordering::Release);
                info!(%node_id, draining, "edge node registered with control plane");
                heartbeat_interval_secs.clamp(2, 60)
            }
            other => {
                warn!(?other, "did not receive valid NodeWelcome from center");
                continue;
            }
        };

        let mut tick_1s = tokio::time::interval(Duration::from_secs(1));
        tick_1s.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut hb_tick = tokio::time::interval(Duration::from_secs(hb_secs));
        hb_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let idle_limit = Duration::from_secs((hb_secs * 3).max(30));
        let mut last_rx = Instant::now();

        let mut revoked = false;
        loop {
            tokio::select! {
                _ = wait_true(&mut shutdown) => {
                    let _ = ws_stream.close(None).await;
                    return;
                }
                _ = tick_1s.tick() => {
                    runtime.tick_1s();
                }
                _ = hb_tick.tick() => {
                    if last_rx.elapsed() > idle_limit {
                        warn!("edge WSS control link timed out waiting for center activity");
                        let _ = ws_stream.close(None).await;
                        break;
                    }
                    let hb = serde_json::to_string(&runtime.heartbeat_msg()).unwrap();
                    if ws_stream.send(WsMessage::Text(hb.into())).await.is_err() {
                        break;
                    }
                    if ws_stream.send(WsMessage::Ping(Vec::new().into())).await.is_err() {
                        break;
                    }
                }
                _ = runtime.heartbeat_notify.notified() => {
                    let hb = serde_json::to_string(&runtime.heartbeat_msg()).unwrap();
                    if ws_stream.send(WsMessage::Text(hb.into())).await.is_err() {
                        break;
                    }
                }
                Some(ev) = event_rx.recv() => {
                    let txt = serde_json::to_string(&ev).unwrap();
                    if ws_stream.send(WsMessage::Text(txt.into())).await.is_err() {
                        break;
                    }
                }
                msg = ws_stream.next() => {
                    match msg {
                        Some(Ok(WsMessage::Text(txt))) => {
                            last_rx = Instant::now();
                            match serde_json::from_str::<CenterToEdge>(&txt) {
                                Ok(CenterToEdge::KickSession { session_id }) => {
                                    if let Ok(sid) = u64::from_str_radix(session_id.trim(), 16) {
                                        runtime.end_session(sid, "admin_kick");
                                    }
                                }
                                Ok(CenterToEdge::SetDrain { draining }) => {
                                    runtime.draining.store(draining, Ordering::Release);
                                    info!(draining, "edge node drain state updated");
                                }
                                Ok(CenterToEdge::QuerySessionDebug { req_id, session_id }) => {
                                    let reply = match u64::from_str_radix(session_id.trim(), 16) {
                                        Ok(sid) => match runtime.session_debug(sid) {
                                            Some(debug) => EdgeToCenter::SessionDebugReply {
                                                req_id,
                                                found: true,
                                                debug: Some(Box::new(debug)),
                                                error: None,
                                            },
                                            None => EdgeToCenter::SessionDebugReply {
                                                req_id,
                                                found: false,
                                                debug: None,
                                                error: Some("session not active on edge node".into()),
                                            },
                                        },
                                        Err(_) => EdgeToCenter::SessionDebugReply {
                                            req_id,
                                            found: false,
                                            debug: None,
                                            error: Some("invalid session id".into()),
                                        },
                                    };
                                    let txt = serde_json::to_string(&reply).unwrap();
                                    if ws_stream.send(WsMessage::Text(txt.into())).await.is_err() {
                                        break;
                                    }
                                }
                                Ok(CenterToEdge::RevokeNode) => {
                                    warn!("edge node revoked by control plane");
                                    runtime.admitting.store(false, Ordering::Release);
                                    *runtime.node_id.lock().unwrap() = None;
                                    runtime.verifier.clear();
                                    runtime.end_all_sessions("revoked");
                                    revoked = true;
                                    break;
                                }
                                Ok(CenterToEdge::Superseded) => {
                                    warn!("edge control WSS superseded by newer connection; reconnecting without interrupting active sessions");
                                    let _ = ws_stream.close(None).await;
                                    break;
                                }
                                Ok(CenterToEdge::NodeWelcome { .. }) => {}
                                Err(e) => debug!("ignoring unrecognized center WSS payload: {e}"),
                            }
                        }
                        Some(Ok(WsMessage::Ping(p))) => {
                            last_rx = Instant::now();
                            let _ = ws_stream.send(WsMessage::Pong(p)).await;
                        }
                        Some(Ok(WsMessage::Pong(_))) | Some(Ok(WsMessage::Binary(_))) => {
                            last_rx = Instant::now();
                        }
                        Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                        _ => {}
                    }
                }
            }
        }

        if revoked {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                _ = wait_true(&mut shutdown) => break,
            }
        } else {
            tokio::select! {
                _ = tokio::time::sleep(backoff) => {}
                _ = wait_true(&mut shutdown) => break,
            }
            backoff = (backoff * 2).min(Duration::from_secs(15));
        }
    }
}

async fn wait_true(rx: &mut watch::Receiver<bool>) {
    while !*rx.borrow_and_update() {
        if rx.changed().await.is_err() {
            return;
        }
    }
}

pub async fn start_relay_node(mut cfg: RelayNodeConfig) -> Result<RelayNodeHandle> {
    let srv_cfg = relay_quic_server_config(
        std::mem::take(&mut cfg.cert_chain),
        cfg.cert_key.clone_key(),
    )?;
    let endpoint = probe_mux::bind_endpoint(cfg.listen, srv_cfg)?;
    let local_addr = endpoint.local_addr()?;
    if cfg.public_addr.starts_with(':') || cfg.public_addr.ends_with(":0") {
        cfg.public_addr = local_addr.to_string();
    }
    let cert_fp = cfg.cert_fp.clone();

    let (shutdown, mut shutdown_rx) = watch::channel(false);
    let (event_tx, event_rx) = mpsc::channel(256);
    let runtime = EdgeRuntime::new(event_tx);

    let ws_runtime = runtime.clone();
    let ws_shutdown = shutdown.subscribe();
    let accept_runtime = runtime.clone();
    let accept_ep = endpoint.clone();

    let join = tokio::spawn(async move {
        let ws_task = tokio::spawn(ws_control_loop(ws_runtime, cfg, event_rx, ws_shutdown));
        let mut conns = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                _ = wait_true(&mut shutdown_rx) => break,
                incoming = accept_ep.accept() => match incoming {
                    Some(inc) => {
                        let rt = accept_runtime.clone();
                        conns.spawn(rt.handle_incoming(inc));
                    }
                    None => break,
                },
                Some(_) = conns.join_next() => {}
            }
        }
        accept_runtime.end_all_sessions("shutdown");
        accept_ep.close(VarInt::from_u32(0), b"relay shutdown");
        ws_task.abort();
        let _ = ws_task.await;
    });

    Ok(RelayNodeHandle {
        local_addr,
        cert_fp,
        shutdown,
        join,
    })
}

pub async fn run_relay_node(cfg: RelayNodeConfig) -> Result<()> {
    let handle = start_relay_node(cfg).await?;
    info!(addr = %handle.local_addr, fp = %handle.cert_fp, "Airhand Plus edge relay node started");
    shutdown_signal().await;
    info!("shutting down edge relay node");
    let _ = handle.shutdown.send(true);
    let _ = handle.join.await;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut s) = signal(SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = term => {}
    }
}
