use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airhand_proto::files::{self, reset};
use airhand_proto::signal::NodeLatency;
use airhand_proto::{
    CENTER_NODE_ID, MAX_FILE_STREAMS, MAX_FRAME_STREAMS, Role, SessionHeader, SessionLane, datagram,
};
use anyhow::{Context, Result, anyhow, bail};
use bytes::Bytes;
use quinn::{ReadError, RecvStream, SendStream, VarInt, WriteError};
use rand::Rng;
use tokio::sync::watch;
use tokio::time::timeout;
use tracing::{debug, info};

use super::limits::SlotGuard;
use super::throttle::{BandwidthTracker, SessionThrottle};
use super::{ActiveSessionSnapshot, Broker, HANDSHAKE_TIMEOUT, SignalTx};
use crate::nodes::{EdgeSessionStats, ServerMode};

const PENDING_TTL: Duration = Duration::from_secs(20);
const EDGE_PENDING_TTL: Duration = Duration::from_secs(45);
const EDGE_HEARTBEAT_STALE: Duration = Duration::from_secs(25);

#[derive(Debug, Clone)]
pub(super) struct EdgeSessionLive {
    pub(super) node_id: String,
    pub(super) node_name: String,
    pub(super) relay_bytes: u64,
    pub(super) file_bytes: u64,
    pub(super) current_bps: u64,
    pub(super) path_mode: &'static str,
    pub(super) last_seen: Instant,
}

pub(super) struct Session {
    pub(super) host: (u64, quinn::Connection),
    pub(super) ctrl: (u64, quinn::Connection),
    pub(super) host_tx: SignalTx,
    pub(super) ctrl_tx: SignalTx,
    pub(super) host_peer: SocketAddr,
    pub(super) ctrl_peer: SocketAddr,
    pub(super) host_code: u32,
    pub(super) host_device_id: Option<String>,
    pub(super) host_user_id: Option<String>,
    pub(super) host_name: String,
    pub(super) host_os: String,
    pub(super) host_ip: String,
    pub(super) ctrl_user_id: Option<String>,
    pub(super) ctrl_username: Option<String>,
    pub(super) ctrl_name: String,
    pub(super) ctrl_ip: String,
    pub(super) same_account: bool,
    pub(super) guest_throttled: bool,
    pub(super) throttle_kbps: Option<u64>,
    pub(super) file_limit: Option<u64>,
    pub(super) throttle: Option<Arc<SessionThrottle>>,
    pub(super) control_throttle: Option<Arc<SessionThrottle>>,
    pub(super) routed_to_edge: bool,
    pub(super) candidate_node_ids: Vec<String>,
    pub(super) relay_node_id: Mutex<Option<String>>,
    pub(super) relay_node_name: Mutex<String>,
    pub(super) center_activated: AtomicBool,
    pub(super) edge_live: Mutex<Option<EdgeSessionLive>>,
    pub(super) host_latencies_at_start: Vec<NodeLatency>,
    pub(super) ctrl_latencies_at_start: Vec<NodeLatency>,
    pub(super) created: Instant,
    pub(super) started_at_unix: i64,
    pub(super) opened: [u8; 2],
    pub(super) frames: [u16; 2],
    pub(super) files: [u16; 2],
    pub(super) file_bytes: Arc<AtomicU64>,
    pub(super) relay_bytes: Arc<AtomicU64>,
    pub(super) prev_relay_bytes: AtomicU64,
    pub(super) current_bps: AtomicU64,
    pub(super) last_video_ms: Arc<AtomicU64>,
    pub(super) ended: watch::Sender<bool>,
    pub(super) _slot: SlotGuard,
    pub(super) label: String,
}

const CONTROL: u8 = 1 << SessionLane::Control.number();

impl Session {
    pub(super) fn started(&self) -> bool {
        self.opened.iter().all(|o| o & CONTROL != 0)
    }

    pub(super) fn peer_of(&self, conn_id: u64) -> Option<&quinn::Connection> {
        if conn_id == self.host.0 {
            Some(&self.ctrl.1)
        } else if conn_id == self.ctrl.0 {
            Some(&self.host.1)
        } else {
            None
        }
    }

    pub(super) fn path_mode(&self) -> &'static str {
        if self.routed_to_edge && !self.center_activated.load(Ordering::Acquire) {
            if let Some(edge) = self.edge_live.lock().unwrap().as_ref() {
                return edge.path_mode;
            }
            return "starting";
        }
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

pub(crate) fn reject(recv: RecvStream) {
    reject_with(recv, 1);
}

pub(crate) fn reject_with(mut recv: RecvStream, code: u32) {
    let _ = recv.stop(VarInt::from_u32(code));
}

pub(crate) struct Budget {
    pub(crate) left: Option<u64>,
    pub(crate) counted: [Arc<AtomicU64>; 2],
}

pub(crate) struct Meter {
    pub(crate) session_bytes: Arc<AtomicU64>,
    pub(crate) global_bytes: Arc<AtomicU64>,
    pub(crate) bandwidth: Arc<BandwidthTracker>,
    pub(crate) video_tick: Option<(Instant, Arc<AtomicU64>)>,
    pub(crate) throttle: Option<Arc<SessionThrottle>>,
}

enum Stop {
    Reset(VarInt),
    Stopped(VarInt),
    OverLimit,
    Other,
}

pub(crate) async fn pipe(
    mut rx: RecvStream,
    mut tx: SendStream,
    mut ended: watch::Receiver<bool>,
    mut budget: Option<Budget>,
    meter: Meter,
    watch_stopped: bool,
) {
    let stopped = watch_stopped.then(|| tx.stopped());
    let mut ended_wait = ended.clone();
    let copy = async {
        let mut chunks = [const { Bytes::new() }; 16];
        loop {
            let n = match rx.read_chunks(&mut chunks).await {
                Ok(Some(n)) => n,
                Ok(None) => return Ok(()),
                Err(ReadError::Reset(code)) => return Err(Stop::Reset(code)),
                Err(_) => return Err(Stop::Other),
            };
            let batch = &mut chunks[..n];
            let batch_bytes: u64 = batch.iter().map(|chunk| chunk.len() as u64).sum();
            if let Some(b) = &mut budget {
                if let Some(left) = &mut b.left {
                    *left = left.checked_sub(batch_bytes).ok_or(Stop::OverLimit)?;
                }
                for c in &b.counted {
                    c.fetch_add(batch_bytes, Ordering::Relaxed);
                }
            }
            if batch_bytes > 0
                && let Some(t) = &meter.throttle
                && !t.acquire(batch_bytes as usize, &mut ended).await
            {
                return Err(Stop::Other);
            }
            if batch_bytes > 0 {
                meter
                    .session_bytes
                    .fetch_add(batch_bytes, Ordering::Relaxed);
                meter.global_bytes.fetch_add(batch_bytes, Ordering::Relaxed);
                meter.bandwidth.record(batch_bytes as usize);
                if let Some((created, last_video)) = &meter.video_tick {
                    last_video.store(created.elapsed().as_millis() as u64, Ordering::Relaxed);
                }
            }
            match tx.write_all_chunks(batch).await {
                Ok(()) => {}
                Err(WriteError::Stopped(code)) => return Err(Stop::Stopped(code)),
                Err(_) => return Err(Stop::Other),
            }
        }
    };
    let r = tokio::select! {
        r = copy => r,
        _ = ended_wait.wait_for(|e| *e) => Err(Stop::Other),
        r = async {
            match stopped {
                Some(stopped) => stopped.await,
                None => std::future::pending().await,
            }
        } => Err(match r {
            Ok(Some(code)) => Stop::Stopped(code),
            _ => Stop::Other,
        }),
    };
    let zero = VarInt::from_u32(0);
    let limit = VarInt::from_u32(reset::RELAY_LIMIT);
    let (reset_with, stop_with) = match r {
        Ok(()) => {
            let _ = tx.finish();
            return;
        }
        Err(Stop::Reset(code)) => (code, zero),
        Err(Stop::Stopped(code)) => (zero, code),
        Err(Stop::OverLimit) => (limit, limit),
        Err(Stop::Other) => (zero, zero),
    };
    let _ = tx.reset(reset_with);
    let _ = rx.stop(stop_with);
}

impl Broker {
    pub(super) fn insert_session(&self, id: u64, s: Session) -> u64 {
        let mut sessions = self.sessions.lock();
        let mut final_id = id.max(1);
        if sessions.contains_key(&final_id) {
            let mut rng = rand::rng();
            final_id = loop {
                let candidate: u64 = rng.random();
                if candidate != 0 && !sessions.contains_key(&candidate) {
                    break candidate;
                }
            };
        }
        sessions.insert(final_id, s);
        final_id
    }

    pub(super) fn end_session(&self, id: u64) {
        self.end_session_with_reason(id, "closed");
    }

    pub(super) fn end_session_with_reason(&self, id: u64, reason: &str) -> bool {
        let s = self.sessions.lock().remove(&id);
        let Some(s) = s else {
            return false;
        };
        s.ended.send_replace(true);
        let edge_live = s.edge_live.lock().unwrap().clone();
        let center_active = !s.routed_to_edge || s.center_activated.load(Ordering::Acquire);
        let (file_bytes, relay_bytes, node_id, node_name) = if !center_active {
            if let Some(edge) = &edge_live {
                (
                    edge.file_bytes,
                    edge.relay_bytes,
                    Some(edge.node_id.clone()),
                    edge.node_name.clone(),
                )
            } else {
                (
                    s.file_bytes.load(Ordering::Relaxed),
                    s.relay_bytes.load(Ordering::Relaxed),
                    s.relay_node_id.lock().unwrap().clone(),
                    s.relay_node_name.lock().unwrap().clone(),
                )
            }
        } else {
            (
                s.file_bytes.load(Ordering::Relaxed),
                s.relay_bytes.load(Ordering::Relaxed),
                s.relay_node_id.lock().unwrap().clone(),
                s.relay_node_name.lock().unwrap().clone(),
            )
        };
        if s.routed_to_edge && !center_active {
            {
                let mut kicked = self.recently_kicked_edge.lock().unwrap();
                let now = Instant::now();
                if kicked.len() >= super::MAX_RECENTLY_KICKED_EDGE {
                    kicked.retain(|_, (_, ts)| {
                        now.saturating_duration_since(*ts) < Duration::from_secs(60)
                    });
                }
                if kicked.len() < super::MAX_RECENTLY_KICKED_EDGE {
                    kicked.insert(id, (s.candidate_node_ids.clone(), now));
                }
            }
            if matches!(reason, "admin_kick" | "device_unbound" | "guest_disabled") {
                self.nodes.kick_session(id, &s.candidate_node_ids);
            }
        }
        if file_bytes > 0 {
            info!(
                session_id = id,
                file_bytes,
                relay_bytes,
                reason,
                "{}: session ended, {} of clipboard files relayed",
                s.label,
                crate::format_size(file_bytes)
            );
        } else {
            info!(
                session_id = id,
                relay_bytes, reason, "{}: session ended", s.label
            );
        }
        if tokio::runtime::Handle::try_current().is_ok() {
            let store = self.store.clone();
            let sid_hex = format!("{id:016x}");
            let reason = reason.to_string();
            tokio::spawn(async move {
                let _ = store
                    .log_connection_end_with_node(
                        sid_hex,
                        relay_bytes,
                        file_bytes,
                        reason,
                        node_id,
                        Some(node_name),
                    )
                    .await;
            });
        }
        true
    }

    pub fn force_kick_session(&self, session_id: u64) -> bool {
        self.end_session_with_reason(session_id, "admin_kick")
    }

    pub fn kick_host_sessions(&self, code: u32) -> usize {
        let ids: Vec<u64> = {
            let sessions = self.sessions.lock();
            sessions
                .iter()
                .filter(|(_, s)| s.host_code == code)
                .map(|(&id, _)| id)
                .collect()
        };
        let mut kicked = 0;
        for id in ids {
            if self.end_session_with_reason(id, "admin_kick") {
                kicked += 1;
            }
        }
        kicked
    }

    pub fn kick_guest_sessions(&self) -> usize {
        let ids: Vec<u64> = {
            let sessions = self.sessions.lock();
            sessions
                .iter()
                .filter(|(_, s)| s.guest_throttled)
                .map(|(&id, _)| id)
                .collect()
        };
        let mut kicked = 0;
        for id in ids {
            if self.end_session_with_reason(id, "guest_disabled") {
                kicked += 1;
            }
        }
        kicked
    }

    pub(super) fn end_conn_sessions(&self, conn_id: u64, reason: &str) {
        let ids: Vec<u64> = {
            let sessions = self.sessions.lock();
            sessions
                .iter()
                .filter(|(_, s)| {
                    (s.host.0 == conn_id || s.ctrl.0 == conn_id)
                        && (!s.routed_to_edge || s.center_activated.load(Ordering::Acquire))
                })
                .map(|(&id, _)| id)
                .collect()
        };
        for id in ids {
            self.end_session_with_reason(id, reason);
        }
    }

    pub(super) fn kick_same_account_sessions_for_host(&self, host_code: u32) -> usize {
        let ids: Vec<u64> = {
            let sessions = self.sessions.lock();
            sessions
                .iter()
                .filter(|(_, s)| s.host_code == host_code && s.same_account)
                .map(|(&id, _)| id)
                .collect()
        };
        let mut kicked = 0;
        for id in ids {
            if self.end_session_with_reason(id, "device_unbound") {
                kicked += 1;
            }
        }
        kicked
    }

    pub fn kick_user_sessions(&self, user_id: &str) -> usize {
        let ids: Vec<u64> = {
            let sessions = self.sessions.lock();
            sessions
                .iter()
                .filter(|(_, s)| {
                    s.host_user_id.as_deref() == Some(user_id)
                        || s.ctrl_user_id.as_deref() == Some(user_id)
                })
                .map(|(&id, _)| id)
                .collect()
        };
        let mut kicked = 0;
        for id in ids {
            if self.end_session_with_reason(id, "admin_kick") {
                kicked += 1;
            }
        }
        kicked
    }

    pub fn sync_edge_heartbeat(&self, node_id: &str, node_name: &str, stats: &[EdgeSessionStats]) {
        let now = Instant::now();
        let mut node_updates: Vec<(String, String)> = Vec::new();
        {
            let sessions = self.sessions.lock();
            for st in stats {
                let Ok(sid) = u64::from_str_radix(st.session_id.trim(), 16) else {
                    continue;
                };
                let Some(s) = sessions.get(&sid) else {
                    continue;
                };
                if !s.routed_to_edge
                    || s.center_activated.load(Ordering::Acquire)
                    || !s.candidate_node_ids.iter().any(|c| c == node_id)
                {
                    continue;
                }
                let path_mode = match st.path_mode.as_str() {
                    "direct" => "direct",
                    "relayed" => "relayed",
                    _ => "starting",
                };
                *s.edge_live.lock().unwrap() = Some(EdgeSessionLive {
                    node_id: node_id.to_string(),
                    node_name: node_name.to_string(),
                    relay_bytes: st.relay_bytes,
                    file_bytes: st.file_bytes,
                    current_bps: st.current_bps,
                    path_mode,
                    last_seen: now,
                });
                let mut cur_nid = s.relay_node_id.lock().unwrap();
                if cur_nid.as_deref() != Some(node_id) {
                    *cur_nid = Some(node_id.to_string());
                    *s.relay_node_name.lock().unwrap() = node_name.to_string();
                    node_updates.push((st.session_id.clone(), node_name.to_string()));
                }
            }
        }
        if !node_updates.is_empty() && tokio::runtime::Handle::try_current().is_ok() {
            let store = self.store.clone();
            let nid = node_id.to_string();
            tokio::spawn(async move {
                for (sid_hex, name) in node_updates {
                    let _ = store
                        .update_connection_log_node(sid_hex, Some(nid.clone()), name)
                        .await;
                }
            });
        }
    }

    pub fn complete_edge_session(
        &self,
        node_id: &str,
        node_name: &str,
        session_id: u64,
        relay_bytes: u64,
        file_bytes: u64,
        end_reason: &str,
    ) {
        let removed = {
            let mut sessions = self.sessions.lock();
            let matches_edge = sessions.get(&session_id).is_some_and(|s| {
                s.routed_to_edge
                    && !s.center_activated.load(Ordering::Acquire)
                    && (s
                        .edge_live
                        .lock()
                        .unwrap()
                        .as_ref()
                        .is_some_and(|e| e.node_id == node_id)
                        || s.candidate_node_ids.iter().any(|c| c == node_id))
            });
            if matches_edge {
                sessions.remove(&session_id)
            } else {
                None
            }
        };
        let authorized = if let Some(s) = removed {
            s.ended.send_replace(true);
            info!(
                session_id,
                node_id,
                relay_bytes,
                file_bytes,
                reason = end_reason,
                "{}: edge session ended",
                s.label
            );
            true
        } else {
            let mut kicked = self.recently_kicked_edge.lock().unwrap();
            if kicked
                .get(&session_id)
                .is_some_and(|(candidates, _)| candidates.iter().any(|c| c == node_id))
            {
                kicked.remove(&session_id);
                true
            } else {
                false
            }
        };
        if !authorized {
            return;
        }
        if tokio::runtime::Handle::try_current().is_ok() {
            let store = self.store.clone();
            let sid_hex = format!("{session_id:016x}");
            let reason = end_reason.to_string();
            let nid = Some(node_id.to_string());
            let nname = Some(node_name.to_string());
            tokio::spawn(async move {
                let _ = store
                    .log_connection_end_with_node(
                        sid_hex,
                        relay_bytes,
                        file_bytes,
                        reason,
                        nid,
                        nname,
                    )
                    .await;
            });
        }
    }

    pub fn handle_edge_node_offline(&self, node_id: &str) {
        let ids: Vec<u64> = {
            let sessions = self.sessions.lock();
            sessions
                .iter()
                .filter(|(_, s)| {
                    !s.center_activated.load(Ordering::Acquire)
                        && s.edge_live
                            .lock()
                            .unwrap()
                            .as_ref()
                            .is_some_and(|e| e.node_id == node_id)
                })
                .map(|(&id, _)| id)
                .collect()
        };
        for id in ids {
            self.end_session_with_reason(id, "node_offline");
        }
    }

    pub fn tick_session_rates(&self) {
        let sessions = self.sessions.lock();
        for s in sessions.values() {
            if s.routed_to_edge && !s.center_activated.load(Ordering::Acquire) {
                continue;
            }
            let total = s.relay_bytes.load(Ordering::Relaxed);
            let prev = s.prev_relay_bytes.swap(total, Ordering::Relaxed);
            s.current_bps
                .store(total.saturating_sub(prev), Ordering::Relaxed);
        }
    }

    pub fn active_sessions_snapshot(&self) -> Vec<ActiveSessionSnapshot> {
        let sessions = self.sessions.lock();
        let mut out: Vec<_> = sessions
            .iter()
            .map(|(&id, s)| {
                let center_active = !s.routed_to_edge || s.center_activated.load(Ordering::Acquire);
                let edge = if !center_active {
                    s.edge_live.lock().unwrap().clone()
                } else {
                    None
                };
                let (relay_node_id, relay_node_name, relay_bytes, file_bytes, current_bps) =
                    if let Some(e) = edge {
                        (
                            Some(e.node_id),
                            e.node_name,
                            e.relay_bytes,
                            e.file_bytes,
                            e.current_bps,
                        )
                    } else {
                        (
                            s.relay_node_id.lock().unwrap().clone(),
                            s.relay_node_name.lock().unwrap().clone(),
                            s.relay_bytes.load(Ordering::Relaxed),
                            s.file_bytes.load(Ordering::Relaxed),
                            s.current_bps.load(Ordering::Relaxed),
                        )
                    };
                ActiveSessionSnapshot {
                    session_id: format!("{id:016x}"),
                    host_code: s.host_code,
                    host_device_id: s.host_device_id.clone(),
                    host_user_id: s.host_user_id.clone(),
                    host_name: s.host_name.clone(),
                    host_ip: s.host_ip.clone(),
                    controller_user_id: s.ctrl_user_id.clone(),
                    controller_username: s.ctrl_username.clone(),
                    controller_name: s.ctrl_name.clone(),
                    controller_ip: s.ctrl_ip.clone(),
                    same_account: s.same_account,
                    guest_throttled: s.guest_throttled,
                    throttle_kbps: s.throttle_kbps,
                    relay_node_id,
                    relay_node_name,
                    path_mode: s.path_mode(),
                    started_at: s.started_at_unix,
                    duration_secs: s.created.elapsed().as_secs(),
                    relay_bytes,
                    file_bytes,
                    current_bps,
                }
            })
            .collect();
        out.sort_by_key(|s| s.started_at);
        out
    }

    pub fn active_session_count_for_user(&self, user_id: &str) -> usize {
        self.sessions
            .lock()
            .values()
            .filter(|s| {
                s.host_user_id.as_deref() == Some(user_id)
                    || s.ctrl_user_id.as_deref() == Some(user_id)
            })
            .count()
    }

    pub(super) fn session_counts(&self) -> (usize, usize) {
        let sessions = self.sessions.lock();
        let starting = sessions
            .values()
            .filter(|s| {
                if s.routed_to_edge && !s.center_activated.load(Ordering::Acquire) {
                    s.edge_live.lock().unwrap().is_none()
                } else {
                    !s.started()
                }
            })
            .count();
        (sessions.len(), starting)
    }

    pub(super) fn expire_sessions(&self, now: Instant) {
        let expired: Vec<(u64, &'static str)> = self
            .sessions
            .lock()
            .iter()
            .filter_map(|(&id, s)| {
                if s.routed_to_edge && !s.center_activated.load(Ordering::Acquire) {
                    let live = s.edge_live.lock().unwrap();
                    match live.as_ref() {
                        None if now.saturating_duration_since(s.created) > EDGE_PENDING_TTL => {
                            Some((id, "timeout"))
                        }
                        Some(e)
                            if now.saturating_duration_since(e.last_seen)
                                > EDGE_HEARTBEAT_STALE =>
                        {
                            Some((id, "edge_lost"))
                        }
                        _ => None,
                    }
                } else if !s.started() && now.saturating_duration_since(s.created) > PENDING_TTL {
                    Some((id, "timeout"))
                } else {
                    None
                }
            })
            .collect();
        for (id, reason) in expired {
            debug!(session_id = id, reason, "expiring stale session");
            self.end_session_with_reason(id, reason);
        }
    }

    pub(super) async fn relay_datagrams(self: Arc<Self>, conn: quinn::Connection, conn_id: u64) {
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
            if self.mode == ServerMode::Control {
                continue;
            }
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
                let found = self.sessions.lock().get(&session_id).and_then(|s| {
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

    pub(super) async fn accept_lanes(
        self: Arc<Self>,
        conn: quinn::Connection,
        conn_id: u64,
        role: Role,
    ) {
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                stream = conn.accept_uni() => {
                    let Ok(recv) = stream else { break };
                    let me = self.clone();
                    tasks.spawn(async move {
                        if let Err(e) = me.forward(conn_id, role, recv).await {
                            debug!(conn_id, "session lane rejected: {e:#}");
                        }
                    });
                }
                Some(_) = tasks.join_next() => {}
            }
        }
    }

    #[cfg(test)]
    pub(super) fn host_frame_streams(&self, session_id: u64) -> u16 {
        self.sessions
            .lock()
            .get(&session_id)
            .map_or(0, |s| s.frames[0])
    }

    fn frame_done(&self, session_id: u64, side: usize, file: bool) {
        if let Some(s) = self.sessions.lock().get_mut(&session_id) {
            let n = if file {
                &mut s.files[side]
            } else {
                &mut s.frames[side]
            };
            *n = n.saturating_sub(1);
        }
    }

    #[cfg(test)]
    pub(super) fn session_file_bytes(&self, session_id: u64) -> u64 {
        self.sessions
            .lock()
            .get(&session_id)
            .map_or(0, |s| s.file_bytes.load(Ordering::Relaxed))
    }

    async fn forward(
        self: Arc<Self>,
        conn_id: u64,
        role: Role,
        mut recv: RecvStream,
    ) -> Result<()> {
        if self.mode == ServerMode::Control {
            reject(recv);
            bail!("control-only node does not relay data lanes");
        }
        let mut hdr = [0u8; SessionHeader::LEN];
        timeout(HANDSHAKE_TIMEOUT, recv.read_exact(&mut hdr))
            .await
            .context("timed out reading the session header")??;
        let Some(h) = SessionHeader::decode(&hdr) else {
            reject(recv);
            bail!("invalid session header");
        };
        let session_id = h.session_id;
        let lane = h.lane;
        let file = lane == SessionLane::File;
        let is_video = matches!(lane, SessionLane::Video(_));
        let mut switched_to_center = false;
        let found = {
            let mut sessions = self.sessions.lock();
            sessions.get_mut(&session_id).and_then(|s| {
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
                if s.routed_to_edge && !s.center_activated.swap(true, Ordering::AcqRel) {
                    *s.relay_node_id.lock().unwrap() = Some(CENTER_NODE_ID.to_string());
                    *s.relay_node_name.lock().unwrap() = "Center".to_string();
                    switched_to_center = true;
                }
                let peer = s.peer_of(conn_id).expect("one of the two ends").clone();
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
        if switched_to_center && tokio::runtime::Handle::try_current().is_ok() {
            let store = self.store.clone();
            let sid_hex = format!("{session_id:016x}");
            tokio::spawn(async move {
                let _ = store
                    .update_connection_log_node(
                        sid_hex,
                        Some(CENTER_NODE_ID.to_string()),
                        "Center".to_string(),
                    )
                    .await;
            });
        }
        let (peer, ended, side, budget, meter) = match found {
            Some(Ok(found)) => found,
            Some(Err("file_disabled")) => {
                reject_with(recv, reset::RELAY_LIMIT);
                bail!("this session doesn't allow relayed files");
            }
            Some(Err(why)) => {
                reject(recv);
                bail!("session lane {lane:?} rejected: {why}");
            }
            None => {
                reject(recv);
                bail!("no such session on this connection: {session_id}");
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
                Err(anyhow!("can't open the lane to the other end: {r:?}"))
            }
        };
        match lane {
            SessionLane::Video(_) | SessionLane::File => self.frame_done(session_id, side, file),
            SessionLane::Control => self.end_session(session_id),
            SessionLane::Bulk | SessionLane::PortForward => {}
        }
        piped
    }
}
