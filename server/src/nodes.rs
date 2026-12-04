//! 多节点部署模式（`full|control|relay`）、中心 ⇄ 边缘 WSS 控制信令与中继选路调度器。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use airhand_proto::relay::RelayTicketPayload;
use airhand_proto::signal::{RelayAssignment, RelayNodeSummary};
use airhand_proto::{CENTER_NODE_ID, Role};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};

use crate::store::{RelayNodeRecord, now_secs};
use crate::ticket::TicketSigner;

/// 服务器运行模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerMode {
    /// 中心 + 边缘一体化单机模式（支持接入外部边缘节点并将本机中心作为最后兜底）。
    #[default]
    Full,
    /// 纯中心调度与账号控制平面（仅允许已接入的健康边缘节点承担数据面流量）。
    Control,
    /// 纯无状态边缘中继节点（连接中心控制面获取 Ed25519 验签公钥并受管）。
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

/// 边缘节点通过心跳上报的单会话实时状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EdgeSessionStats {
    pub session_id: String,
    pub relay_bytes: u64,
    pub file_bytes: u64,
    pub current_bps: u64,
    pub path_mode: String,
}

/// 边缘节点 ──► 中心节点 WSS JSON 上行消息。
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
}

/// 中心节点 ──► 边缘节点 WSS JSON 下行控制消息。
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
    RevokeNode,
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
}

#[derive(Default)]
struct NodeManagerState {
    live: HashMap<String, LiveNode>,
}

/// 管理所有接入中心的边缘节点连接、运行期实时状态与选路调度。
///
/// 锁边界约束：内部互斥锁为绝对叶子锁，持有期间绝不调用任何 `Broker` 锁或 `.await`。
pub struct NodeManager {
    state: Mutex<NodeManagerState>,
    next_seq: AtomicU64,
    ticket_signer: Arc<TicketSigner>,
    nodes_watch: watch::Sender<Vec<RelayNodeSummary>>,
}

impl NodeManager {
    pub fn new(ticket_signer: Arc<TicketSigner>) -> Arc<Self> {
        let (nodes_watch, _) = watch::channel(Vec::new());
        Arc::new(Self {
            state: Mutex::new(NodeManagerState::default()),
            next_seq: AtomicU64::new(1),
            ticket_signer,
            nodes_watch,
        })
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

    /// 注册新的边缘 WSS 连接，若存在旧连接则向其下发 `RevokeNode` 并替换为当前连接。
    pub fn connect_node(&self, record: RelayNodeRecord, tx: mpsc::Sender<CenterToEdge>) -> u64 {
        let conn_seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let node_id = record.id.clone();
        let (prev_tx, summaries) = {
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
                },
            );
            (prev.map(|p| p.tx), Self::collect_summaries(&state))
        };
        if let Some(old) = prev_tx {
            let _ = old.try_send(CenterToEdge::RevokeNode);
        }
        self.broadcast_if_changed(summaries);
        conn_seq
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
        active_sessions: usize,
        current_bps: u64,
        relay_total_bytes: u64,
        file_total_bytes: u64,
        sessions: Vec<EdgeSessionStats>,
    ) {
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

    /// 断开边缘连接；仅当 `conn_seq` 仍为当前活跃连接时清理并返回 `true`。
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

    pub fn is_online(&self, node_id: &str) -> bool {
        self.state.lock().unwrap().live.contains_key(node_id)
    }

    /// 管理员更新节点配置或 Drain 状态后同步运行期状态并通知在线边缘节点。
    pub fn sync_record(&self, record: RelayNodeRecord) {
        let mut to_send: Option<(mpsc::Sender<CenterToEdge>, CenterToEdge)> = None;
        let summaries = {
            let mut state = self.state.lock().unwrap();
            if let Some(node) = state.live.get_mut(&record.id) {
                let prev_draining = node.record.draining;
                let disabled_now = record.disabled;
                let tx = node.tx.clone();
                if disabled_now {
                    state.live.remove(&record.id);
                    to_send = Some((tx, CenterToEdge::RevokeNode));
                } else {
                    let next_draining = record.draining;
                    node.record = record;
                    if prev_draining != next_draining {
                        to_send = Some((
                            tx,
                            CenterToEdge::SetDrain {
                                draining: next_draining,
                            },
                        ));
                    }
                }
            }
            Self::collect_summaries(&state)
        };
        if let Some((tx, cmd)) = to_send {
            let _ = tx.try_send(cmd);
        }
        self.broadcast_if_changed(summaries);
    }

    pub fn revoke_node(&self, node_id: &str) {
        let (tx_opt, summaries) = {
            let mut state = self.state.lock().unwrap();
            let tx = state.live.remove(node_id).map(|n| n.tx);
            (tx, Self::collect_summaries(&state))
        };
        if let Some(tx) = tx_opt {
            let _ = tx.try_send(CenterToEdge::RevokeNode);
        }
        self.broadcast_if_changed(summaries);
    }

    pub fn kick_session(&self, session_id: u64, candidate_node_ids: &[String]) {
        let sid_hex = format!("{session_id:016x}");
        let targets: Vec<mpsc::Sender<CenterToEdge>> = {
            let state = self.state.lock().unwrap();
            if candidate_node_ids.is_empty() {
                state
                    .live
                    .values()
                    .filter(|n| n.sessions.iter().any(|s| s.session_id == sid_hex))
                    .map(|n| n.tx.clone())
                    .collect()
            } else {
                candidate_node_ids
                    .iter()
                    .filter(|id| id.as_str() != CENTER_NODE_ID)
                    .filter_map(|id| state.live.get(id.as_str()).map(|n| n.tx.clone()))
                    .collect()
            }
        };
        for tx in targets {
            let _ = tx.try_send(CenterToEdge::KickSession {
                session_id: sid_hex.clone(),
            });
        }
    }

    /// 汇总在线边缘节点的总实时带宽、总字节与活跃会话数。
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

    /// 为一次新会话选路并签发 Ed25519 票据。
    ///
    /// * `Full` 模式下：无健康边缘节点时返回空候选列表（表示沿用中心既有转发通道）；存在健康边缘时末尾附带 `CENTER_NODE_ID` 兜底；
    /// * `Control` 模式下：无健康边缘节点直接返回 `Err(())` 触发 [`airhand_proto::signal::ConnectError::NoRelayAvailable`]。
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

        // 第二顺位优先挑不同区域的最高分边缘节点；若无跨区节点则退而选同区次优边缘节点。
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

        // 0 nodes: Full falls back to center cleanly, Control rejects.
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

        // Connect 3 nodes across regions; mark n3 draining so it is excluded.
        let (tx1, _rx1) = mpsc::channel(8);
        let (tx2, _rx2) = mpsc::channel(8);
        let (tx3, _rx3) = mpsc::channel(8);
        let r1 = mk_record("n1", "ap-east", false);
        let r2 = mk_record("n2", "us-west", false);
        let r3 = mk_record("n3", "ap-east", true);
        let s1 = mgr.connect_node(r1.clone(), tx1);
        let s2 = mgr.connect_node(r2.clone(), tx2);
        let s3 = mgr.connect_node(r3.clone(), tx3);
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

        // Preferred node locks primary candidate to n2 even with higher RTT.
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
        assert_eq!(pinned.host_relays.len(), 3); // n2, n1, __center__
        assert_eq!(pinned.host_relays[2].node_id, CENTER_NODE_ID);
    }
}
