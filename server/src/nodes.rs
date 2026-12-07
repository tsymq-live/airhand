use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airhand_proto::debug::RelaySessionDebug;
use airhand_proto::relay::RelayTicketPayload;
use airhand_proto::signal::{RelayAssignment, RelayNodeSummary};
use airhand_proto::{CENTER_NODE_ID, Role};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot, watch};

use crate::store::{RelayNodeRecord, now_secs};
use crate::ticket::TicketSigner;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerMode {
    #[default]
    Full,
    Control,
    Relay,
}

impl ServerMode {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "full" => Ok(Self::Full),
            "control" => Ok(Self::Control),
            "relay" => Ok(Self::Relay),
            other => bail!("invalid server mode '{other}' (expected full, control, or relay)"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Control => "control",
            Self::Relay => "relay",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EdgeSessionStats {
    pub session_id: String,
    pub relay_bytes: u64,
    pub file_bytes: u64,
    pub current_bps: u64,
    pub path_mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum EdgeToCenter {
    #[serde(rename_all = "camelCase")]
    NodeHello {
        public_addr: String,
        cert_fp: String,
        version: String,
        region_hint: String,
    },
    #[serde(rename_all = "camelCase")]
    NodeHeartbeat {
        active_sessions: usize,
        current_bps: u64,
        relay_total_bytes: u64,
        file_total_bytes: u64,
        sessions: Vec<EdgeSessionStats>,
    },
    #[serde(rename_all = "camelCase")]
    SessionEnded {
        session_id: String,
        relay_bytes: u64,
        file_bytes: u64,
        started_at: i64,
        ended_at: i64,
        end_reason: String,
    },
    #[serde(rename_all = "camelCase")]
    SessionDebugReply {
        req_id: u64,
        found: bool,
        debug: Option<Box<RelaySessionDebug>>,
        error: Option<String>,
    },
}

pub struct EdgeHeartbeat {
    pub active_sessions: usize,
    pub current_bps: u64,
    pub relay_total_bytes: u64,
    pub file_total_bytes: u64,
    pub sessions: Vec<EdgeSessionStats>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CenterToEdge {
    #[serde(rename_all = "camelCase")]
    NodeWelcome {
        node_id: String,
        ticket_public_keys: Vec<String>,
        draining: bool,
        heartbeat_interval_secs: u64,
    },
    #[serde(rename_all = "camelCase")]
    KickSession { session_id: String },
    #[serde(rename_all = "camelCase")]
    SetDrain { draining: bool },
    #[serde(rename_all = "camelCase")]
    QuerySessionDebug { req_id: u64, session_id: String },
    #[serde(rename_all = "camelCase")]
    RevokeNode,
    #[serde(rename_all = "camelCase")]
    Superseded,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodesSummary {
    pub total: usize,
    pub online: usize,
    pub draining: usize,
    pub offline: usize,
    pub total_bps: u64,
    pub total_active_sessions: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminRelayNodeView {
    #[serde(flatten)]
    pub record: RelayNodeRecord,
    pub active_sessions: usize,
    pub current_bps: u64,
    pub relay_total_bytes: u64,
    pub file_total_bytes: u64,
    pub connected: bool,
}

pub struct ScheduledRelays {
    pub host_relays: Vec<RelayAssignment>,
    pub ctrl_relays: Vec<RelayAssignment>,
    pub candidate_node_ids: Vec<String>,
    pub primary_node_id: Option<String>,
    pub primary_node_name: String,
    pub routed_to_edge: bool,
}

#[derive(Clone)]
struct LiveNode {
    conn_seq: u64,
    record: RelayNodeRecord,
    ready: bool,
    active_sessions: usize,
    current_bps: u64,
    relay_total_bytes: u64,
    file_total_bytes: u64,
    sessions: Vec<EdgeSessionStats>,
    last_heartbeat: Instant,
    tx: mpsc::Sender<CenterToEdge>,
    close_tx: watch::Sender<bool>,
}

#[derive(Default)]
struct NodeManagerState {
    live: HashMap<String, LiveNode>,
}

type DebugReply = (bool, Option<RelaySessionDebug>, Option<String>);

const MAX_NODE_DEBUG_WAITERS: usize = 1024;

struct NodeDebugWaiterGuard<'a> {
    map: &'a Mutex<HashMap<(String, u64), oneshot::Sender<DebugReply>>>,
    key: (String, u64),
}

impl Drop for NodeDebugWaiterGuard<'_> {
    fn drop(&mut self) {
        self.map.lock().unwrap().remove(&self.key);
    }
}

fn send_or_close(tx: &mpsc::Sender<CenterToEdge>, close_tx: &watch::Sender<bool>, cmd: CenterToEdge) {
    if tx.try_send(cmd).is_err() {
        let _ = close_tx.send(true);
    }
}

pub struct NodeManager {
    state: Mutex<NodeManagerState>,
    next_seq: AtomicU64,
    ticket_signer: Arc<TicketSigner>,
    nodes_watch: watch::Sender<Vec<RelayNodeSummary>>,
    debug_waiters: Mutex<HashMap<(String, u64), oneshot::Sender<DebugReply>>>,
}

impl NodeManager {
    pub fn new(ticket_signer: Arc<TicketSigner>) -> Arc<Self> {
        let (nodes_watch, _) = watch::channel(Vec::new());
        Arc::new(Self {
            state: Mutex::new(NodeManagerState::default()),
            next_seq: AtomicU64::new(1),
            ticket_signer,
            nodes_watch,
            debug_waiters: Mutex::default(),
        })
    }

    pub fn live_node_meta(&self, node_id: &str) -> Option<(String, String, String)> {
        let state = self.state.lock().unwrap();
        state.live.get(node_id).map(|n| {
            (
                n.record.name.clone(),
                n.record.region.clone(),
                n.record.public_addr.clone(),
            )
        })
    }

    pub fn resolve_session_debug(
        &self,
        node_id: &str,
        req_id: u64,
        found: bool,
        debug: Option<RelaySessionDebug>,
        error: Option<String>,
    ) {
        if let Some(tx) = self
            .debug_waiters
            .lock()
            .unwrap()
            .remove(&(node_id.to_string(), req_id))
        {
            let _ = tx.send((found, debug, error));
        }
    }

    pub async fn query_session_debug(
        &self,
        node_id: &str,
        session_id: u64,
        wait: Duration,
    ) -> Result<Option<RelaySessionDebug>, String> {
        use rand::Rng as _;

        let tx = {
            let state = self.state.lock().unwrap();
            state.live.get(node_id).map(|n| n.tx.clone())
        };
        let Some(tx) = tx else {
            return Err(format!("edge node '{node_id}' is offline"));
        };
        let (wtx, wrx) = oneshot::channel();
        let (req_id, key) = {
            let mut map = self.debug_waiters.lock().unwrap();
            if map.len() >= MAX_NODE_DEBUG_WAITERS {
                return Err("too many pending edge debug queries".into());
            }
            let mut rng = rand::rng();
            let req_id = loop {
                let candidate = rng.random::<u64>().max(1);
                let k = (node_id.to_string(), candidate);
                if !map.contains_key(&k) {
                    break candidate;
                }
            };
            let k = (node_id.to_string(), req_id);
            map.insert(k.clone(), wtx);
            (req_id, k)
        };
        let _guard = NodeDebugWaiterGuard {
            map: &self.debug_waiters,
            key,
        };
        if tx
            .send(CenterToEdge::QuerySessionDebug {
                req_id,
                session_id: format!("{session_id:016x}"),
            })
            .await
            .is_err()
        {
            return Err(format!("failed to send debug query to edge node '{node_id}'"));
        }
        match tokio::time::timeout(wait, wrx).await {
            Ok(Ok((true, Some(d), _))) => Ok(Some(d)),
            Ok(Ok((_, _, Some(err)))) => Err(err),
            Ok(Ok((false, _, None))) | Ok(Ok((true, None, None))) => Ok(None),
            Ok(Err(_)) => Err("edge debug query canceled".into()),
            Err(_) => Err(format!("timed out querying edge node '{node_id}'")),
        }
    }

    pub fn subscribe_nodes(&self) -> watch::Receiver<Vec<RelayNodeSummary>> {
        self.nodes_watch.subscribe()
    }

    pub fn healthy_summaries(&self) -> Vec<RelayNodeSummary> {
        let state = self.state.lock().unwrap();
        Self::collect_summaries(&state)
    }

    fn collect_summaries(state: &NodeManagerState) -> Vec<RelayNodeSummary> {
        let mut out: Vec<_> = state
            .live
            .values()
            .filter(|n| {
                n.ready
                    && !n.record.disabled
                    && !n.record.draining
                    && !n.record.public_addr.trim().is_empty()
                    && !n.record.cert_fp.trim().is_empty()
            })
            .map(|n| RelayNodeSummary {
                id: n.record.id.clone(),
                name: n.record.name.clone(),
                region: n.record.region.clone(),
                addr: n.record.public_addr.clone(),
                cert_fp: n.record.cert_fp.clone(),
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    fn broadcast_if_changed(&self, summaries: Vec<RelayNodeSummary>) {
        self.nodes_watch.send_if_modified(|cur| {
            if cur.len() == summaries.len()
                && cur.iter().zip(&summaries).all(|(a, b)| {
                    a.id == b.id
                        && a.name == b.name
                        && a.region == b.region
                        && a.addr == b.addr
                        && a.cert_fp == b.cert_fp
                })
            {
                false
            } else {
                *cur = summaries;
                true
            }
        });
    }

    pub fn connect_node(
        &self,
        record: RelayNodeRecord,
        tx: mpsc::Sender<CenterToEdge>,
    ) -> (u64, watch::Receiver<bool>) {
        let conn_seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let node_id = record.id.clone();
        let (close_tx, close_rx) = watch::channel(false);
        let (prev, summaries) = {
            let mut state = self.state.lock().unwrap();
            let prev = state.live.insert(
                node_id,
                LiveNode {
                    conn_seq,
                    record,
                    ready: false,
                    active_sessions: 0,
                    current_bps: 0,
                    relay_total_bytes: 0,
                    file_total_bytes: 0,
                    sessions: Vec::new(),
                    last_heartbeat: Instant::now(),
                    tx,
                    close_tx,
                },
            );
            (
                prev.map(|p| (p.tx, p.close_tx)),
                Self::collect_summaries(&state),
            )
        };
        if let Some((old_tx, old_close)) = prev {
            send_or_close(&old_tx, &old_close, CenterToEdge::Superseded);
        }
        self.broadcast_if_changed(summaries);
        (conn_seq, close_rx)
    }

    pub fn on_hello(&self, node_id: &str, conn_seq: u64, record: RelayNodeRecord) {
        let summaries = {
            let mut state = self.state.lock().unwrap();
            if let Some(node) = state.live.get_mut(node_id)
                && node.conn_seq == conn_seq
            {
                node.record = record;
                node.ready = true;
                node.last_heartbeat = Instant::now();
            }
            Self::collect_summaries(&state)
        };
        self.broadcast_if_changed(summaries);
    }

    pub fn on_heartbeat(
        &self,
        node_id: &str,
        conn_seq: u64,
        hb: EdgeHeartbeat,
    ) {
        let EdgeHeartbeat {
            active_sessions,
            current_bps,
            relay_total_bytes,
            file_total_bytes,
            sessions,
        } = hb;
        let mut state = self.state.lock().unwrap();
        if let Some(node) = state.live.get_mut(node_id)
            && node.conn_seq == conn_seq
        {
            node.active_sessions = active_sessions;
            node.current_bps = current_bps;
            node.relay_total_bytes = relay_total_bytes;
            node.file_total_bytes = file_total_bytes;
            node.sessions = sessions;
            node.last_heartbeat = Instant::now();
        }
    }

    pub fn disconnect_node(&self, node_id: &str, conn_seq: u64) -> bool {
        let (removed, summaries) = {
            let mut state = self.state.lock().unwrap();
            let matches = state
                .live
                .get(node_id)
                .is_some_and(|n| n.conn_seq == conn_seq);
            if matches {
                state.live.remove(node_id);
            }
            (matches, Self::collect_summaries(&state))
        };
        if removed {
            self.broadcast_if_changed(summaries);
        }
        removed
    }

    pub fn sweep_stale_nodes(&self, max_age: Duration) -> Vec<String> {
        let mut stale_ids = Vec::new();
        let mut to_close = Vec::new();
        let summaries = {
            let mut state = self.state.lock().unwrap();
            let now = Instant::now();
            state.live.retain(|id, n| {
                if now.saturating_duration_since(n.last_heartbeat) > max_age {
                    stale_ids.push(id.clone());
                    to_close.push(n.close_tx.clone());
                    false
                } else {
                    true
                }
            });
            (!stale_ids.is_empty()).then(|| Self::collect_summaries(&state))
        };
        for close_tx in to_close {
            let _ = close_tx.send(true);
        }
        if let Some(summaries) = summaries {
            self.broadcast_if_changed(summaries);
        }
        stale_ids
    }

    pub fn is_online(&self, node_id: &str) -> bool {
        self.state.lock().unwrap().live.contains_key(node_id)
    }

    pub fn sync_record(&self, record: RelayNodeRecord) {
        let mut to_send: Option<(mpsc::Sender<CenterToEdge>, watch::Sender<bool>, CenterToEdge)> =
            None;
        let summaries = {
            let mut state = self.state.lock().unwrap();
            if let Some(node) = state.live.get_mut(&record.id) {
                let prev_draining = node.record.draining;
                let disabled_now = record.disabled;
                let tx = node.tx.clone();
                let close_tx = node.close_tx.clone();
                if disabled_now {
                    state.live.remove(&record.id);
                    to_send = Some((tx, close_tx, CenterToEdge::RevokeNode));
                } else {
                    let next_draining = record.draining;
                    node.record = record;
                    if prev_draining != next_draining {
                        to_send = Some((
                            tx,
                            close_tx,
                            CenterToEdge::SetDrain {
                                draining: next_draining,
                            },
                        ));
                    }
                }
            }
            Self::collect_summaries(&state)
        };
        if let Some((tx, close_tx, cmd)) = to_send {
            send_or_close(&tx, &close_tx, cmd);
        }
        self.broadcast_if_changed(summaries);
    }

    pub fn revoke_node(&self, node_id: &str) {
        let (target, summaries) = {
            let mut state = self.state.lock().unwrap();
            let target = state.live.remove(node_id).map(|n| (n.tx, n.close_tx));
            (target, Self::collect_summaries(&state))
        };
        if let Some((tx, close_tx)) = target {
            send_or_close(&tx, &close_tx, CenterToEdge::RevokeNode);
        }
        self.broadcast_if_changed(summaries);
    }

    pub fn kick_session(&self, session_id: u64, candidate_node_ids: &[String]) {
        let sid_hex = format!("{session_id:016x}");
        let targets: Vec<(mpsc::Sender<CenterToEdge>, watch::Sender<bool>)> = {
            let state = self.state.lock().unwrap();
            if candidate_node_ids.is_empty() {
                state
                    .live
                    .values()
                    .filter(|n| n.sessions.iter().any(|s| s.session_id == sid_hex))
                    .map(|n| (n.tx.clone(), n.close_tx.clone()))
                    .collect()
            } else {
                candidate_node_ids
                    .iter()
                    .filter(|id| id.as_str() != CENTER_NODE_ID)
                    .filter_map(|id| {
                        state
                            .live
                            .get(id.as_str())
                            .map(|n| (n.tx.clone(), n.close_tx.clone()))
                    })
                    .collect()
            }
        };
        for (tx, close_tx) in targets {
            send_or_close(
                &tx,
                &close_tx,
                CenterToEdge::KickSession {
                    session_id: sid_hex.clone(),
                },
            );
        }
    }

    pub fn aggregate_runtime_stats(&self) -> (u64, u64, u64, usize) {
        let state = self.state.lock().unwrap();
        let mut total_bps = 0u64;
        let mut total_relay = 0u64;
        let mut total_file = 0u64;
        let mut total_sessions = 0usize;
        for n in state.live.values() {
            total_bps = total_bps.saturating_add(n.current_bps);
            total_relay = total_relay.saturating_add(n.relay_total_bytes);
            total_file = total_file.saturating_add(n.file_total_bytes);
            total_sessions = total_sessions.saturating_add(n.active_sessions);
        }
        (total_bps, total_relay, total_file, total_sessions)
    }

    pub fn merge_admin_views(
        &self,
        records: Vec<RelayNodeRecord>,
    ) -> (Vec<AdminRelayNodeView>, NodesSummary) {
        let state = self.state.lock().unwrap();
        let mut summary = NodesSummary {
            total: records.len(),
            ..Default::default()
        };
        let mut views = Vec::with_capacity(records.len());
        for mut rec in records {
            if let Some(live) = state.live.get(&rec.id) {
                rec.status = if rec.draining || live.record.draining {
                    "draining".into()
                } else {
                    "online".into()
                };
                if live.record.draining || rec.draining {
                    summary.draining += 1;
                } else {
                    summary.online += 1;
                }
                summary.total_bps = summary.total_bps.saturating_add(live.current_bps);
                summary.total_active_sessions = summary
                    .total_active_sessions
                    .saturating_add(live.active_sessions);
                views.push(AdminRelayNodeView {
                    record: rec,
                    active_sessions: live.active_sessions,
                    current_bps: live.current_bps,
                    relay_total_bytes: live.relay_total_bytes,
                    file_total_bytes: live.file_total_bytes,
                    connected: true,
                });
            } else {
                rec.status = "offline".into();
                summary.offline += 1;
                views.push(AdminRelayNodeView {
                    record: rec,
                    active_sessions: 0,
                    current_bps: 0,
                    relay_total_bytes: 0,
                    file_total_bytes: 0,
                    connected: false,
                });
            }
        }
        (views, summary)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn schedule_relays(
        &self,
        mode: ServerMode,
        session_id: u64,
        host_latencies: &HashMap<String, u32>,
        ctrl_latencies: &HashMap<String, u32>,
        preferred_node: Option<&str>,
        max_relay_kbps: Option<u64>,
        file_limit: Option<u64>,
        guest_throttled: bool,
    ) -> std::result::Result<ScheduledRelays, ()> {
        if mode == ServerMode::Full && preferred_node == Some(CENTER_NODE_ID) {
            return Ok(ScheduledRelays {
                host_relays: Vec::new(),
                ctrl_relays: Vec::new(),
                candidate_node_ids: Vec::new(),
                primary_node_id: Some(CENTER_NODE_ID.to_string()),
                primary_node_name: "Center".to_string(),
                routed_to_edge: false,
            });
        }
        let candidates: Vec<(LiveNode, f64)> = {
            let state = self.state.lock().unwrap();
            let mut list: Vec<(LiveNode, f64)> = state
                .live
                .values()
                .filter(|n| {
                    if !n.ready
                        || n.record.disabled
                        || n.record.draining
                        || n.record.public_addr.trim().is_empty()
                        || n.record.cert_fp.trim().is_empty()
                    {
                        return false;
                    }
                    let max_sess = n.record.max_sessions.max(1) as usize;
                    let sess_limit = if max_sess <= 10 {
                        max_sess
                    } else {
                        ((max_sess as f64) * 0.9).floor() as usize
                    };
                    if n.active_sessions >= sess_limit.max(1) {
                        return false;
                    }
                    if n.record.max_bandwidth_mbps > 0 {
                        let bps_limit = (n.record.max_bandwidth_mbps as u64) * 900_000 / 8;
                        if n.current_bps >= bps_limit {
                            return false;
                        }
                    }
                    true
                })
                .map(|n| {
                    let h = host_latencies.get(&n.record.id).copied();
                    let c = ctrl_latencies.get(&n.record.id).copied();
                    let rtt_score = match (h, c) {
                        (Some(hv), Some(cv)) => (hv as f64) + (cv as f64),
                        (Some(v), None) | (None, Some(v)) => (v as f64) + 150.0,
                        (None, None) => 400.0,
                    };
                    let max_sess = n.record.max_sessions.max(1) as f64;
                    let sess_ratio = (n.active_sessions as f64) / max_sess;
                    let bw_ratio = if n.record.max_bandwidth_mbps > 0 {
                        (n.current_bps as f64 * 8.0)
                            / ((n.record.max_bandwidth_mbps as f64) * 1_000_000.0)
                    } else {
                        0.0
                    };
                    let weight = n.record.weight.clamp(1, 1000) as f64;
                    let score =
                        (rtt_score + 10.0) * (1.0 + sess_ratio.max(bw_ratio)) * (100.0 / weight);
                    (n.clone(), score)
                })
                .collect();
            list.sort_by(|a, b| {
                a.1.total_cmp(&b.1)
                    .then_with(|| a.0.record.id.cmp(&b.0.record.id))
            });
            list
        };

        if candidates.is_empty() {
            return match mode {
                ServerMode::Control => Err(()),
                ServerMode::Full | ServerMode::Relay => Ok(ScheduledRelays {
                    host_relays: Vec::new(),
                    ctrl_relays: Vec::new(),
                    candidate_node_ids: Vec::new(),
                    primary_node_id: Some(CENTER_NODE_ID.to_string()),
                    primary_node_name: "Center".to_string(),
                    routed_to_edge: false,
                }),
            };
        }

        let primary_idx = preferred_node
            .and_then(|pref| candidates.iter().position(|(n, _)| n.record.id == pref))
            .unwrap_or(0);
        let primary = &candidates[primary_idx].0;

        let secondary = candidates
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != primary_idx)
            .find(|(_, (n, _))| {
                !primary.record.region.is_empty()
                    && !n.record.region.is_empty()
                    && n.record.region != primary.record.region
            })
            .or_else(|| {
                candidates
                    .iter()
                    .enumerate()
                    .find(|(i, _)| *i != primary_idx)
            })
            .map(|(_, (n, _))| n);

        let mut selected = vec![primary];
        if let Some(sec) = secondary {
            selected.push(sec);
        }

        let exp_unix = now_secs() + 60;
        let mut host_relays = Vec::with_capacity(selected.len() + 1);
        let mut ctrl_relays = Vec::with_capacity(selected.len() + 1);
        let mut candidate_node_ids = Vec::with_capacity(selected.len());

        for node in &selected {
            let host_ticket = self
                .ticket_signer
                .sign(&RelayTicketPayload {
                    session_id,
                    node_id: node.record.id.clone(),
                    role: Role::Host,
                    exp_unix,
                    max_relay_kbps,
                    file_limit,
                    guest_throttled,
                })
                .map_err(|_| ())?;
            let ctrl_ticket = self
                .ticket_signer
                .sign(&RelayTicketPayload {
                    session_id,
                    node_id: node.record.id.clone(),
                    role: Role::Controller,
                    exp_unix,
                    max_relay_kbps,
                    file_limit,
                    guest_throttled,
                })
                .map_err(|_| ())?;

            host_relays.push(RelayAssignment {
                node_id: node.record.id.clone(),
                addr: node.record.public_addr.clone(),
                cert_fp: node.record.cert_fp.clone(),
                ticket: host_ticket,
            });
            ctrl_relays.push(RelayAssignment {
                node_id: node.record.id.clone(),
                addr: node.record.public_addr.clone(),
                cert_fp: node.record.cert_fp.clone(),
                ticket: ctrl_ticket,
            });
            candidate_node_ids.push(node.record.id.clone());
        }

        if mode == ServerMode::Full {
            let center = RelayAssignment {
                node_id: CENTER_NODE_ID.to_string(),
                addr: String::new(),
                cert_fp: String::new(),
                ticket: Vec::new(),
            };
            host_relays.push(center.clone());
            ctrl_relays.push(center);
        }

        Ok(ScheduledRelays {
            host_relays,
            ctrl_relays,
            candidate_node_ids,
            primary_node_id: Some(primary.record.id.clone()),
            primary_node_name: primary.record.name.clone(),
            routed_to_edge: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_record(id: &str, region: &str, draining: bool) -> RelayNodeRecord {
        RelayNodeRecord {
            id: id.into(),
            name: format!("Node {id}"),
            region: region.into(),
            public_addr: format!("{id}.example.com:4433"),
            cert_fp: "ab".repeat(32),
            weight: 100,
            max_bandwidth_mbps: 1000,
            max_sessions: 100,
            draining,
            disabled: false,
            status: "online".into(),
            version: "0.4.1".into(),
            last_heartbeat_at: Some(1_700_000_000),
            created_at: 1_700_000_000,
        }
    }

    #[test]
    fn schedules_lowest_rtt_cross_region_fallback_preferred_and_mode_guards() {
        let (signer, _) = TicketSigner::from_pkcs8_or_generate(None, None).unwrap();
        let mgr = NodeManager::new(Arc::new(signer));

        assert!(
            mgr.schedule_relays(
                ServerMode::Control,
                1,
                &HashMap::new(),
                &HashMap::new(),
                None,
                None,
                None,
                false
            )
            .is_err()
        );
        let full_empty = mgr
            .schedule_relays(
                ServerMode::Full,
                1,
                &HashMap::new(),
                &HashMap::new(),
                None,
                None,
                None,
                false,
            )
            .unwrap();
        assert!(!full_empty.routed_to_edge);
        assert!(full_empty.host_relays.is_empty());

        let (tx1, _rx1) = mpsc::channel(8);
        let (tx2, _rx2) = mpsc::channel(8);
        let (tx3, _rx3) = mpsc::channel(8);
        let r1 = mk_record("n1", "ap-east", false);
        let r2 = mk_record("n2", "us-west", false);
        let r3 = mk_record("n3", "ap-east", true);
        let (s1, _c1) = mgr.connect_node(r1.clone(), tx1);
        let (s2, _c2) = mgr.connect_node(r2.clone(), tx2);
        let (s3, _c3) = mgr.connect_node(r3.clone(), tx3);
        mgr.on_hello("n1", s1, r1);
        mgr.on_hello("n2", s2, r2);
        mgr.on_hello("n3", s3, r3);

        let mut host_lat = HashMap::new();
        host_lat.insert("n1".into(), 15);
        host_lat.insert("n2".into(), 90);
        host_lat.insert("n3".into(), 5);
        let mut ctrl_lat = HashMap::new();
        ctrl_lat.insert("n1".into(), 20);
        ctrl_lat.insert("n2".into(), 80);
        ctrl_lat.insert("n3".into(), 5);

        let picked = mgr
            .schedule_relays(
                ServerMode::Control,
                99,
                &host_lat,
                &ctrl_lat,
                None,
                Some(2048),
                None,
                true,
            )
            .unwrap();
        assert_eq!(picked.primary_node_id.as_deref(), Some("n1"));
        assert_eq!(picked.candidate_node_ids, vec!["n1", "n2"]);
        assert_eq!(picked.ctrl_relays.len(), 2);

        let pinned = mgr
            .schedule_relays(
                ServerMode::Full,
                100,
                &host_lat,
                &ctrl_lat,
                Some("n2"),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(pinned.primary_node_id.as_deref(), Some("n2"));
        assert_eq!(pinned.host_relays.len(), 3);
        assert_eq!(pinned.host_relays[2].node_id, CENTER_NODE_ID);
    }
}
