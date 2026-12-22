use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use airhand_proto::CENTER_NODE_ID;
use airhand_proto::debug::{
    ControllerSessionDebug, HostSessionDebug, PeerDebugEnvelope, QuicLinkStats, RelaySessionDebug,
};
use airhand_proto::signal::{NodeLatency, ServerMsg};
use serde::Serialize;
use tokio::sync::oneshot;

use super::{Broker, SignalTx};
use crate::store::now_secs;

const DEBUG_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDebugMeta {
    pub session_id: String,
    pub host_code: u32,
    pub host_name: String,
    pub host_os: String,
    pub host_ip: String,
    pub host_device_id: Option<String>,
    pub host_user_id: Option<String>,
    pub controller_name: String,
    pub controller_username: Option<String>,
    pub controller_user_id: Option<String>,
    pub controller_ip: String,
    pub same_account: bool,
    pub guest_throttled: bool,
    pub throttle_kbps: Option<u64>,
    pub file_limit_bytes: Option<u64>,
    pub path_mode: String,
    pub routed_to_edge: bool,
    pub center_activated: bool,
    pub relay_node_id: Option<String>,
    pub relay_node_name: String,
    pub started_at: i64,
    pub duration_secs: u64,
    pub relay_bytes: u64,
    pub file_bytes: u64,
    pub current_bps: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointSummary {
    pub host_public_ip: String,
    pub host_signaling_remote: String,
    pub host_signaling_local: Option<String>,
    pub host_observed_addr: Option<String>,
    pub host_nat_type: Option<String>,
    pub host_port_mapped_addr: Option<String>,
    pub host_direct_method: Option<String>,
    pub host_local_candidates: Vec<String>,
    pub host_direct_peer_addr: Option<String>,
    pub host_socks5_proxy: Option<bool>,
    pub controller_public_ip: String,
    pub controller_signaling_remote: String,
    pub controller_signaling_local: Option<String>,
    pub controller_observed_addr: Option<String>,
    pub controller_nat_type: Option<String>,
    pub controller_port_mapped_addr: Option<String>,
    pub controller_direct_method: Option<String>,
    pub controller_local_candidates: Vec<String>,
    pub controller_direct_peer_addr: Option<String>,
    pub controller_socks5_proxy: Option<bool>,
    pub relay_node_id: Option<String>,
    pub relay_node_name: String,
    pub relay_region: String,
    pub relay_public_addr: Option<String>,
    pub relay_host_addr: Option<String>,
    pub relay_ctrl_addr: Option<String>,
    pub candidate_node_ids: Vec<String>,
    pub effective_media_path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CenterSignalingDebug {
    pub host_quic: QuicLinkStats,
    pub controller_quic: QuicLinkStats,
    pub host_open_frame_streams: u16,
    pub ctrl_open_frame_streams: u16,
    pub host_open_file_streams: u16,
    pub ctrl_open_file_streams: u16,
    pub last_video_ago_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayNodeMatrixEntry {
    pub node_id: String,
    pub node_name: String,
    pub region: String,
    pub public_addr: String,
    pub host_rtt_ms: Option<u32>,
    pub ctrl_rtt_ms: Option<u32>,
    pub combined_rtt_ms: Option<u32>,
    pub host_loss_pct: Option<u8>,
    pub ctrl_loss_pct: Option<u8>,
    pub combined_cost_ms: Option<u32>,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LatencyStage {
    pub id: String,
    pub label: String,
    pub avg_ms: Option<f64>,
    pub max_ms: Option<f64>,
    pub share_pct: f64,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LatencyBreakdown {
    pub stages: Vec<LatencyStage>,
    pub estimated_total_ms: Option<f64>,
    pub network_one_way_ms: Option<f64>,
    pub direct_vs_relay_diff_ms: Option<f64>,
    pub bottleneck_stage: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticFinding {
    pub severity: &'static str,
    pub code: String,
    pub title: String,
    pub detail: String,
    pub suggestion: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDebugResponse {
    pub collected_at: i64,
    pub collected_at_iso: String,
    pub collection_ms: u64,
    pub session: SessionDebugMeta,
    pub endpoints: EndpointSummary,
    pub center_signaling: CenterSignalingDebug,
    pub relay: Option<RelaySessionDebug>,
    pub relay_error: Option<String>,
    pub host: Option<HostSessionDebug>,
    pub host_error: Option<String>,
    pub host_probe_ms: Option<u64>,
    pub controller: Option<ControllerSessionDebug>,
    pub controller_error: Option<String>,
    pub controller_probe_ms: Option<u64>,
    pub latency_matrix: Vec<RelayNodeMatrixEntry>,
    pub breakdown: LatencyBreakdown,
    pub findings: Vec<DiagnosticFinding>,
    pub ai_report: String,
}

pub(crate) fn canonical_addr(a: SocketAddr) -> String {
    SocketAddr::new(a.ip().to_canonical(), a.port()).to_string()
}

pub(crate) fn quic_link_stats(conn: &quinn::Connection) -> QuicLinkStats {
    let st = conn.stats();
    let loss_pct = if st.path.sent_packets > 0 {
        st.path.lost_packets as f64 * 100.0 / st.path.sent_packets as f64
    } else {
        0.0
    };
    QuicLinkStats {
        local_addr: conn.local_ip().map(|ip| ip.to_canonical().to_string()),
        remote_addr: Some(canonical_addr(conn.remote_address())),
        rtt_ms: st.path.rtt.as_secs_f64() * 1000.0,
        min_rtt_ms: st.path.min_rtt.as_secs_f64() * 1000.0,
        cwnd_bytes: st.path.cwnd,
        current_mtu: st.path.current_mtu,
        sent_packets: st.path.sent_packets,
        lost_packets: st.path.lost_packets,
        lost_bytes: st.path.lost_bytes,
        loss_pct,
        congestion_events: st.path.congestion_events,
        black_holes_detected: st.path.black_holes_detected,
        udp_tx_datagrams: st.udp_tx.datagrams,
        udp_tx_bytes: st.udp_tx.bytes,
        udp_rx_datagrams: st.udp_rx.datagrams,
        udp_rx_bytes: st.udp_rx.bytes,
        data_blocked: st.frame_tx.data_blocked,
        stream_data_blocked: st.frame_tx.stream_data_blocked,
        streams_blocked_uni: st.frame_tx.streams_blocked_uni,
        reset_streams: st.frame_tx.reset_stream,
    }
}

fn format_utc_iso(unix_secs: i64) -> String {
    let secs_per_day = 86_400i64;
    let days = unix_secs.div_euclid(secs_per_day);
    let rem = unix_secs.rem_euclid(secs_per_day);
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    // Howard Hinnant civil-from-days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

struct SessionSnap {
    session_id_hex: String,
    host_conn_id: u64,
    ctrl_conn_id: u64,
    host_conn: quinn::Connection,
    ctrl_conn: quinn::Connection,
    host_tx: SignalTx,
    ctrl_tx: SignalTx,
    host_peer: SocketAddr,
    ctrl_peer: SocketAddr,
    host_code: u32,
    host_device_id: Option<String>,
    host_user_id: Option<String>,
    host_name: String,
    host_os: String,
    host_ip: String,
    ctrl_user_id: Option<String>,
    ctrl_username: Option<String>,
    ctrl_name: String,
    ctrl_ip: String,
    same_account: bool,
    guest_throttled: bool,
    throttle_kbps: Option<u64>,
    file_limit_bytes: Option<u64>,
    path_mode: String,
    routed_to_edge: bool,
    center_activated: bool,
    candidate_node_ids: Vec<String>,
    relay_node_id: Option<String>,
    relay_node_name: String,
    edge_live_node_id: Option<String>,
    edge_live_node_name: Option<String>,
    edge_live_relay_bytes: u64,
    edge_live_file_bytes: u64,
    edge_live_current_bps: u64,
    host_latencies_at_start: Vec<NodeLatency>,
    ctrl_latencies_at_start: Vec<NodeLatency>,
    started_at: i64,
    duration_secs: u64,
    relay_bytes: u64,
    file_bytes: u64,
    current_bps: u64,
    host_open_frame_streams: u16,
    ctrl_open_frame_streams: u16,
    host_open_file_streams: u16,
    ctrl_open_file_streams: u16,
    last_video_ago_ms: Option<u64>,
}

const MAX_DEBUG_WAITERS: usize = 1024;

struct DebugWaiterGuard<'a> {
    map: &'a std::sync::Mutex<HashMap<super::DebugWaiterKey, oneshot::Sender<String>>>,
    key: super::DebugWaiterKey,
}

impl Drop for DebugWaiterGuard<'_> {
    fn drop(&mut self) {
        self.map.lock().unwrap().remove(&self.key);
    }
}

impl Broker {
    pub(super) fn resolve_debug_report(
        &self,
        conn_id: u64,
        session_id: u64,
        req_id: u32,
        payload_json: String,
    ) {
        if let Some(tx) = self
            .debug_waiters
            .lock()
            .unwrap()
            .remove(&(conn_id, session_id, req_id))
        {
            let _ = tx.send(payload_json);
        }
    }

    async fn query_peer_debug(
        &self,
        conn_id: u64,
        tx: &SignalTx,
        session_id: u64,
        wait: Duration,
    ) -> (Option<PeerDebugEnvelope>, Option<String>, u64) {
        use rand::Rng as _;

        let t0 = Instant::now();
        let (wtx, wrx) = oneshot::channel();
        let (req_id, key) = {
            let mut map = self.debug_waiters.lock().unwrap();
            if map.len() >= MAX_DEBUG_WAITERS {
                return (
                    None,
                    Some("too many concurrent debug probes".to_string()),
                    t0.elapsed().as_millis() as u64,
                );
            }
            let mut rng = rand::rng();
            let req_id = loop {
                let candidate = rng.random::<u32>().max(1);
                let k = (conn_id, session_id, candidate);
                if !map.contains_key(&k) {
                    break candidate;
                }
            };
            let k = (conn_id, session_id, req_id);
            map.insert(k, wtx);
            (req_id, k)
        };
        let _guard = DebugWaiterGuard {
            map: &self.debug_waiters,
            key,
        };
        if tx
            .send(ServerMsg::SessionDebugRequest { req_id, session_id })
            .is_err()
        {
            return (
                None,
                Some("signaling channel full or closed".to_string()),
                t0.elapsed().as_millis() as u64,
            );
        }
        match tokio::time::timeout(wait, wrx).await {
            Ok(Ok(payload)) => {
                let elapsed = t0.elapsed().as_millis() as u64;
                match serde_json::from_str::<PeerDebugEnvelope>(&payload) {
                    Ok(env) => (Some(env), None, elapsed),
                    Err(e) => (None, Some(format!("malformed peer debug JSON: {e}")), elapsed),
                }
            }
            Ok(Err(_)) => (
                None,
                Some("debug waiter dropped".to_string()),
                t0.elapsed().as_millis() as u64,
            ),
            Err(_) => (
                None,
                Some("timed out waiting for peer debug reply (peer is busy or unreachable)".to_string()),
                t0.elapsed().as_millis() as u64,
            ),
        }
    }

    pub async fn collect_session_debug(&self, session_id: u64) -> Option<SessionDebugResponse> {
        let start = Instant::now();
        // Acquire ONLY `sessions` lock briefly, snapshot all handles/metadata, then release before doing anything else.
        let snap = {
            let sessions = self.sessions.lock();
            let s = sessions.get(&session_id)?;
            let edge = if s.routed_to_edge && !s.center_activated.load(Ordering::Acquire) {
                s.edge_live.lock().unwrap().clone()
            } else {
                None
            };
            let now_rel = s.created.elapsed().as_millis() as u64;
            let last_ms = s.last_video_ms.load(Ordering::Relaxed);
            SessionSnap {
                session_id_hex: format!("{session_id:016x}"),
                host_conn_id: s.host.0,
                ctrl_conn_id: s.ctrl.0,
                host_conn: s.host.1.clone(),
                ctrl_conn: s.ctrl.1.clone(),
                host_tx: s.host_tx.clone(),
                ctrl_tx: s.ctrl_tx.clone(),
                host_peer: s.host_peer,
                ctrl_peer: s.ctrl_peer,
                host_code: s.host_code,
                host_device_id: s.host_device_id.clone(),
                host_user_id: s.host_user_id.clone(),
                host_name: s.host_name.clone(),
                host_os: s.host_os.clone(),
                host_ip: s.host_ip.clone(),
                ctrl_user_id: s.ctrl_user_id.clone(),
                ctrl_username: s.ctrl_username.clone(),
                ctrl_name: s.ctrl_name.clone(),
                ctrl_ip: s.ctrl_ip.clone(),
                same_account: s.same_account,
                guest_throttled: s.guest_throttled,
                throttle_kbps: s.throttle_kbps,
                file_limit_bytes: s.file_limit,
                path_mode: s.path_mode().to_string(),
                routed_to_edge: s.routed_to_edge,
                center_activated: s.center_activated.load(Ordering::Acquire),
                candidate_node_ids: s.candidate_node_ids.clone(),
                relay_node_id: s.relay_node_id.lock().unwrap().clone(),
                relay_node_name: s.relay_node_name.lock().unwrap().clone(),
                edge_live_node_id: edge.as_ref().map(|e| e.node_id.clone()),
                edge_live_node_name: edge.as_ref().map(|e| e.node_name.clone()),
                edge_live_relay_bytes: edge.as_ref().map_or(0, |e| e.relay_bytes),
                edge_live_file_bytes: edge.as_ref().map_or(0, |e| e.file_bytes),
                edge_live_current_bps: edge.as_ref().map_or(0, |e| e.current_bps),
                host_latencies_at_start: s.host_latencies_at_start.clone(),
                ctrl_latencies_at_start: s.ctrl_latencies_at_start.clone(),
                started_at: s.started_at_unix,
                duration_secs: s.created.elapsed().as_secs(),
                relay_bytes: s.relay_bytes.load(Ordering::Relaxed),
                file_bytes: s.file_bytes.load(Ordering::Relaxed),
                current_bps: s.current_bps.load(Ordering::Relaxed),
                host_open_frame_streams: s.frames[0],
                ctrl_open_frame_streams: s.frames[1],
                host_open_file_streams: s.files[0],
                ctrl_open_file_streams: s.files[1],
                last_video_ago_ms: (last_ms != u64::MAX).then(|| now_rel.saturating_sub(last_ms)),
            }
        };

        // No `sessions` lock held here -> safe to fetch live host latencies & QUIC stats.
        let latest_host_latencies = self
            .live_host_latencies(snap.host_code, snap.host_conn_id)
            .unwrap_or_else(|| snap.host_latencies_at_start.clone());
        let center_host_quic = quic_link_stats(&snap.host_conn);
        let center_ctrl_quic = quic_link_stats(&snap.ctrl_conn);

        let edge_target = if snap.routed_to_edge && !snap.center_activated {
            snap.edge_live_node_id
                .clone()
                .or_else(|| snap.relay_node_id.clone())
                .filter(|id| id.as_str() != CENTER_NODE_ID)
        } else {
            None
        };

        let edge_fut = async {
            if let Some(ref node_id) = edge_target {
                match self
                    .nodes
                    .query_session_debug(node_id, session_id, DEBUG_PROBE_TIMEOUT)
                    .await
                {
                    Ok(Some(mut d)) => {
                        if let Some((name, region, pub_addr)) = self.nodes.live_node_meta(node_id) {
                            if d.node_name.is_empty() {
                                d.node_name = name;
                            }
                            if d.region.is_empty() {
                                d.region = region;
                            }
                            if d.public_addr.is_empty() {
                                d.public_addr = pub_addr;
                            }
                        }
                        (Some(d), None)
                    }
                    Ok(None) => (
                        None,
                        Some(format!("session not active on edge node '{node_id}'")),
                    ),
                    Err(e) => (None, Some(e)),
                }
            } else {
                let d = RelaySessionDebug {
                    node_id: CENTER_NODE_ID.to_string(),
                    node_name: if snap.relay_node_name.is_empty() {
                        "Center".to_string()
                    } else {
                        snap.relay_node_name.clone()
                    },
                    region: "center".to_string(),
                    public_addr: String::new(),
                    is_edge: false,
                    path_mode: snap.path_mode.clone(),
                    duration_secs: snap.duration_secs,
                    relay_bytes: snap.relay_bytes,
                    file_bytes: snap.file_bytes,
                    current_bps: snap.current_bps,
                    host_addr: Some(canonical_addr(snap.host_peer)),
                    ctrl_addr: Some(canonical_addr(snap.ctrl_peer)),
                    host_quic: Some(center_host_quic.clone()),
                    ctrl_quic: Some(center_ctrl_quic.clone()),
                    host_open_frame_streams: snap.host_open_frame_streams,
                    ctrl_open_frame_streams: snap.ctrl_open_frame_streams,
                    host_open_file_streams: snap.host_open_file_streams,
                    ctrl_open_file_streams: snap.ctrl_open_file_streams,
                    guest_throttled: snap.guest_throttled,
                    throttle_kbps: snap.throttle_kbps,
                    last_video_ago_ms: snap.last_video_ago_ms,
                };
                (Some(d), None)
            }
        };

        let host_fut = self.query_peer_debug(
            snap.host_conn_id,
            &snap.host_tx,
            session_id,
            DEBUG_PROBE_TIMEOUT,
        );
        let ctrl_fut = self.query_peer_debug(
            snap.ctrl_conn_id,
            &snap.ctrl_tx,
            session_id,
            DEBUG_PROBE_TIMEOUT,
        );

        let ((mut relay, relay_error), (host_env, host_err_tx, host_probe_ms), (ctrl_env, ctrl_err_tx, ctrl_probe_ms)) =
            tokio::join!(edge_fut, host_fut, ctrl_fut);

        let (host, host_error) = match host_env {
            Some(env) if env.found && env.host.is_some() => (env.host, env.error),
            Some(env) => (None, env.error.or(host_err_tx)),
            None => (None, host_err_tx),
        };
        let (controller, controller_error) = match ctrl_env {
            Some(env) if env.found && env.controller.is_some() => (env.controller, env.error),
            Some(env) => (None, env.error.or(ctrl_err_tx)),
            None => (None, ctrl_err_tx),
        };

        // Determine selected relay node identity accurately
        let active_relay_id = relay
            .as_ref()
            .map(|r| r.node_id.clone())
            .or_else(|| snap.edge_live_node_id.clone())
            .or_else(|| snap.relay_node_id.clone())
            .or_else(|| host.as_ref().and_then(|h| h.relay_node_id.clone()))
            .or_else(|| controller.as_ref().and_then(|c| c.relay_node_id.clone()));

        if let Some(ref mut r) = relay
            && r.node_id != CENTER_NODE_ID
            && (r.node_name.is_empty() || r.public_addr.is_empty())
            && let Some((name, region, pub_addr)) = self.nodes.live_node_meta(&r.node_id)
        {
            if r.node_name.is_empty() {
                r.node_name = name;
            }
            if r.region.is_empty() {
                r.region = region;
            }
            if r.public_addr.is_empty() {
                r.public_addr = pub_addr;
            }
        }

        let (relay_node_name, relay_region, relay_public_addr) = if let Some(ref r) = relay {
            (
                if r.node_name.is_empty() {
                    snap.relay_node_name.clone()
                } else {
                    r.node_name.clone()
                },
                r.region.clone(),
                (!r.public_addr.is_empty()).then(|| r.public_addr.clone()),
            )
        } else if let Some(ref nid) = active_relay_id
            && let Some((name, region, pub_addr)) = self.nodes.live_node_meta(nid)
        {
            (
                name,
                region,
                (!pub_addr.is_empty()).then_some(pub_addr),
            )
        } else {
            (
                snap.edge_live_node_name
                    .clone()
                    .unwrap_or_else(|| snap.relay_node_name.clone()),
                String::new(),
                None,
            )
        };

        let effective_media_path = resolve_effective_path(
            &snap.path_mode,
            host.as_ref(),
            controller.as_ref(),
            relay.as_ref(),
        );

        let (eff_relay_bytes, eff_file_bytes, eff_current_bps) = if let Some(ref r) = relay {
            (r.relay_bytes, r.file_bytes, r.current_bps)
        } else if snap.routed_to_edge && !snap.center_activated && snap.edge_live_node_id.is_some()
        {
            (
                snap.edge_live_relay_bytes,
                snap.edge_live_file_bytes,
                snap.edge_live_current_bps,
            )
        } else {
            (snap.relay_bytes, snap.file_bytes, snap.current_bps)
        };

        let session_meta = SessionDebugMeta {
            session_id: snap.session_id_hex.clone(),
            host_code: snap.host_code,
            host_name: snap.host_name.clone(),
            host_os: snap.host_os.clone(),
            host_ip: snap.host_ip.clone(),
            host_device_id: snap.host_device_id.clone(),
            host_user_id: snap.host_user_id.clone(),
            controller_name: snap.ctrl_name.clone(),
            controller_username: snap.ctrl_username.clone(),
            controller_user_id: snap.ctrl_user_id.clone(),
            controller_ip: snap.ctrl_ip.clone(),
            same_account: snap.same_account,
            guest_throttled: snap.guest_throttled,
            throttle_kbps: snap.throttle_kbps,
            file_limit_bytes: snap.file_limit_bytes,
            path_mode: effective_media_path.clone(),
            routed_to_edge: snap.routed_to_edge,
            center_activated: snap.center_activated,
            relay_node_id: active_relay_id.clone(),
            relay_node_name: relay_node_name.clone(),
            started_at: snap.started_at,
            duration_secs: snap.duration_secs,
            relay_bytes: eff_relay_bytes,
            file_bytes: eff_file_bytes,
            current_bps: eff_current_bps,
        };

        let endpoints = EndpointSummary {
            host_public_ip: snap.host_ip.clone(),
            host_signaling_remote: canonical_addr(snap.host_peer),
            host_signaling_local: center_host_quic.local_addr.clone(),
            host_observed_addr: host
                .as_ref()
                .and_then(|h| h.direct.observed_addr.clone()),
            host_nat_type: host.as_ref().and_then(|h| h.direct.nat_type.clone()),
            host_port_mapped_addr: host
                .as_ref()
                .and_then(|h| h.direct.port_mapped_addr.clone()),
            host_direct_method: host.as_ref().and_then(|h| h.direct.direct_method.clone()),
            host_local_candidates: host
                .as_ref()
                .map(|h| h.direct.local_candidates.clone())
                .unwrap_or_default(),
            host_direct_peer_addr: host
                .as_ref()
                .and_then(|h| h.direct.direct_peer_addr.clone()),
            host_socks5_proxy: host.as_ref().map(|h| h.socks5_proxy),
            controller_public_ip: snap.ctrl_ip.clone(),
            controller_signaling_remote: canonical_addr(snap.ctrl_peer),
            controller_signaling_local: center_ctrl_quic.local_addr.clone(),
            controller_observed_addr: controller
                .as_ref()
                .and_then(|c| c.observed_addr.clone()),
            controller_nat_type: controller.as_ref().and_then(|c| c.nat_type.clone()),
            controller_port_mapped_addr: controller
                .as_ref()
                .and_then(|c| c.port_mapped_addr.clone()),
            controller_direct_method: controller.as_ref().and_then(|c| c.direct_method.clone()),
            controller_local_candidates: controller
                .as_ref()
                .map(|c| c.local_candidates.clone())
                .unwrap_or_default(),
            controller_direct_peer_addr: controller
                .as_ref()
                .and_then(|c| c.direct_peer_addr.clone()),
            controller_socks5_proxy: controller.as_ref().map(|c| c.socks5_proxy),
            relay_node_id: active_relay_id.clone(),
            relay_node_name: relay_node_name.clone(),
            relay_region,
            relay_public_addr,
            relay_host_addr: relay.as_ref().and_then(|r| r.host_addr.clone()),
            relay_ctrl_addr: relay.as_ref().and_then(|r| r.ctrl_addr.clone()),
            candidate_node_ids: snap.candidate_node_ids.clone(),
            effective_media_path,
        };

        let center_signaling = CenterSignalingDebug {
            host_quic: center_host_quic,
            controller_quic: center_ctrl_quic,
            host_open_frame_streams: snap.host_open_frame_streams,
            ctrl_open_frame_streams: snap.ctrl_open_frame_streams,
            host_open_file_streams: snap.host_open_file_streams,
            ctrl_open_file_streams: snap.ctrl_open_file_streams,
            last_video_ago_ms: snap.last_video_ago_ms,
        };

        let summaries = self.nodes.healthy_summaries();
        let host_lats = host
            .as_ref()
            .filter(|h| !h.node_latencies.is_empty())
            .map(|h| h.node_latencies.as_slice())
            .unwrap_or(&latest_host_latencies);
        let ctrl_lats = controller
            .as_ref()
            .filter(|c| !c.node_latencies.is_empty())
            .map(|c| c.node_latencies.as_slice())
            .unwrap_or(&snap.ctrl_latencies_at_start);
        let center_host_rtt = (center_signaling.host_quic.rtt_ms > 0.0
            && center_signaling.host_quic.rtt_ms.is_finite())
        .then_some(center_signaling.host_quic.rtt_ms.round() as u32);
        let center_ctrl_rtt = (center_signaling.controller_quic.rtt_ms > 0.0
            && center_signaling.controller_quic.rtt_ms.is_finite())
        .then_some(center_signaling.controller_quic.rtt_ms.round() as u32);
        let latency_matrix = build_latency_matrix(
            &summaries,
            &snap.candidate_node_ids,
            active_relay_id.as_deref(),
            host_lats,
            ctrl_lats,
            center_host_rtt,
            center_ctrl_rtt,
        );

        let breakdown = compute_breakdown(
            &endpoints.effective_media_path,
            host.as_ref(),
            controller.as_ref(),
            relay.as_ref(),
        );

        let findings = analyze_findings(
            &session_meta,
            &endpoints,
            &center_signaling,
            relay.as_ref(),
            relay_error.as_deref(),
            host.as_ref(),
            host_error.as_deref(),
            controller.as_ref(),
            controller_error.as_deref(),
            &latency_matrix,
            &breakdown,
        );

        let collected_at = now_secs();
        let collected_at_iso = format_utc_iso(collected_at);
        let collection_ms = start.elapsed().as_millis() as u64;

        let mut resp = SessionDebugResponse {
            collected_at,
            collected_at_iso,
            collection_ms,
            session: session_meta,
            endpoints,
            center_signaling,
            relay,
            relay_error,
            host,
            host_error,
            host_probe_ms: Some(host_probe_ms),
            controller,
            controller_error,
            controller_probe_ms: Some(ctrl_probe_ms),
            latency_matrix,
            breakdown,
            findings,
            ai_report: String::new(),
        };
        resp.ai_report = build_ai_report(&resp);
        Some(resp)
    }
}

fn parse_ip_str(raw: &str) -> Option<std::net::IpAddr> {
    let trimmed = raw.trim();
    if let Ok(sa) = trimmed.parse::<SocketAddr>() {
        return Some(sa.ip().to_canonical());
    }
    if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.split(']').next())
        && let Ok(ip) = inner.parse::<std::net::IpAddr>()
    {
        return Some(ip.to_canonical());
    }
    trimmed
        .parse::<std::net::IpAddr>()
        .ok()
        .map(|ip| ip.to_canonical())
}

fn is_fake_or_tun_addr_str(raw: &str) -> bool {
    let Some(ip) = parse_ip_str(raw) else {
        return false;
    };
    match ip {
        std::net::IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            a == 198 && (b == 18 || b == 19)
        }
        std::net::IpAddr::V6(v6) => {
            let [s0, s1, s2, ..] = v6.segments();
            s0 == 0xfdfe && s1 == 0xdcba && s2 == 0x9876
        }
    }
}

fn resolve_effective_path(
    server_mode: &str,
    host: Option<&HostSessionDebug>,
    ctrl: Option<&ControllerSessionDebug>,
    relay: Option<&RelaySessionDebug>,
) -> String {
    if let Some(h) = host
        && (h.direct.media_path == "direct" || h.direct.media_path == "relay")
    {
        if h.direct.media_path == "direct" {
            return "direct".to_string();
        }
        return "relayed".to_string();
    }
    if let Some(c) = ctrl {
        if c.media_path == "direct" {
            return "direct".to_string();
        }
        if c.media_path == "relay" {
            return "relayed".to_string();
        }
    }
    if let Some(r) = relay {
        return r.path_mode.clone();
    }
    server_mode.to_string()
}

fn build_latency_matrix(
    summaries: &[airhand_proto::signal::RelayNodeSummary],
    candidate_ids: &[String],
    selected_id: Option<&str>,
    host_lats: &[NodeLatency],
    ctrl_lats: &[NodeLatency],
    center_host_rtt_ms: Option<u32>,
    center_ctrl_rtt_ms: Option<u32>,
) -> Vec<RelayNodeMatrixEntry> {
    let mut meta_map: HashMap<&str, (&str, &str, &str)> = HashMap::new();
    for n in summaries {
        meta_map.insert(n.id.as_str(), (&n.name, &n.region, &n.addr));
    }
    let mut host_map: HashMap<&str, &NodeLatency> = HashMap::new();
    for l in host_lats {
        host_map.insert(l.node_id.as_str(), l);
    }
    let mut ctrl_map: HashMap<&str, &NodeLatency> = HashMap::new();
    for l in ctrl_lats {
        ctrl_map.insert(l.node_id.as_str(), l);
    }

    let mut ids: BTreeMap<String, ()> = BTreeMap::new();
    for n in summaries {
        ids.insert(n.id.clone(), ());
    }
    for id in candidate_ids {
        ids.insert(id.clone(), ());
    }
    if let Some(sel) = selected_id {
        ids.insert(sel.to_string(), ());
    }
    for l in host_lats {
        ids.insert(l.node_id.clone(), ());
    }
    for l in ctrl_lats {
        ids.insert(l.node_id.clone(), ());
    }

    let mut out: Vec<RelayNodeMatrixEntry> = ids
        .into_keys()
        .map(|id| {
            let (name, region, addr) = meta_map.get(id.as_str()).copied().unwrap_or_else(|| {
                if id == CENTER_NODE_ID {
                    ("Center", "center", "")
                } else {
                    ("", "", "")
                }
            });
            let mut h = host_map.get(id.as_str()).map(|l| l.rtt_ms);
            let mut c = ctrl_map.get(id.as_str()).map(|l| l.rtt_ms);
            if id == CENTER_NODE_ID {
                h = h.or(center_host_rtt_ms);
                c = c.or(center_ctrl_rtt_ms);
            }
            let combined = match (h, c) {
                (Some(hv), Some(cv)) => Some(hv.saturating_add(cv)),
                _ => None,
            };
            RelayNodeMatrixEntry {
                selected: selected_id == Some(id.as_str()),
                node_name: name.to_string(),
                region: region.to_string(),
                public_addr: addr.to_string(),
                host_rtt_ms: h,
                ctrl_rtt_ms: c,
                combined_rtt_ms: combined,
                host_loss_pct: host_map.get(id.as_str()).and_then(|l| l.loss_pct),
                ctrl_loss_pct: ctrl_map.get(id.as_str()).and_then(|l| l.loss_pct),
                combined_cost_ms: h.zip(c).map(|(hv, cv)| {
                    host_map.get(id.as_str()).map_or(hv, |l| l.route_cost_ms())
                        .saturating_add(ctrl_map.get(id.as_str()).map_or(cv, |l| l.route_cost_ms()))
                }),
                node_id: id,
            }
        })
        .collect();

    out.sort_by(|a, b| {
        b.selected
            .cmp(&a.selected)
            .then_with(|| match (a.combined_rtt_ms, b.combined_rtt_ms) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.node_id.cmp(&b.node_id))
    });
    out
}

pub(crate) fn compute_breakdown(
    effective_path: &str,
    host: Option<&HostSessionDebug>,
    ctrl: Option<&ControllerSessionDebug>,
    relay: Option<&RelaySessionDebug>,
) -> LatencyBreakdown {
    let hs = host.and_then(|h| h.streams.first());
    let cs = ctrl.and_then(|c| c.streams.first());
    let cf = ctrl.and_then(|c| c.frontend.as_ref());

    let direct_quic = host
        .and_then(|h| h.direct.direct_quic.as_ref())
        .or_else(|| ctrl.and_then(|c| c.direct_quic.as_ref()));
    let direct_rtt = direct_quic
        .map(|q| q.rtt_ms)
        .or_else(|| host.and_then(|h| h.direct.selector_direct_rtt_ms));

    let relay_total_rtt = relay
        .and_then(|r| match (&r.host_quic, &r.ctrl_quic) {
            (Some(hq), Some(cq)) => Some(hq.rtt_ms + cq.rtt_ms),
            _ => None,
        })
        .or_else(|| match (
            host.and_then(|h| h.relay_quic.as_ref().map(|q| q.rtt_ms)),
            ctrl.and_then(|c| c.relay_quic.as_ref().map(|q| q.rtt_ms)),
        ) {
            (Some(hr), Some(cr)) => Some(hr + cr),
            _ => None,
        })
        .or_else(|| host.and_then(|h| h.direct.selector_relay_rtt_ms));

    let (network_one_way_ms, network_detail) = if effective_path == "direct" {
        if let Some(rtt) = direct_rtt {
            let mut detail = if let Some(dq) = direct_quic
                && dq.min_rtt_ms > 0.0
                && (dq.rtt_ms - dq.min_rtt_ms) > 20.0
            {
                let base = dq.min_rtt_ms / 2.0;
                let q = (dq.rtt_ms - dq.min_rtt_ms) / 2.0;
                format!(
                    "Direct QUIC one-way estimate (RTT {rtt:.1} ms / 2: ~{base:.1} ms base + ~{q:.1} ms queuing)"
                )
            } else {
                format!("Direct QUIC one-way estimate (RTT {rtt:.1} ms / 2)")
            };
            if let Some(dq) = direct_quic
                && let Some(hq) = hs.and_then(|s| s.queue_delay_ms)
                && dq.min_rtt_ms > 0.0
                && hq > (dq.rtt_ms - dq.min_rtt_ms) + 40.0
            {
                let _ = write!(detail, "; asymmetric send-side queuing={hq:.1} ms");
            }
            (Some(rtt / 2.0), detail)
        } else if let Some(app_rtt) = ctrl.and_then(|c| c.app_rtt_ms) {
            (
                Some(app_rtt / 2.0),
                format!("App Ping/Pong one-way estimate (RTT {app_rtt:.1} ms / 2)"),
            )
        } else {
            (None, "Direct network RTT unavailable".to_string())
        }
    } else if let Some(app_rtt) = ctrl.and_then(|c| c.app_rtt_ms) {
        (
            Some(app_rtt / 2.0),
            format!("End-to-end App Ping/Pong one-way estimate (RTT {app_rtt:.1} ms / 2)"),
        )
    } else if let Some(r_rtt) = relay_total_rtt {
        (
            Some(r_rtt / 2.0),
            format!("Relay legs sum one-way estimate ((Host+Ctrl RTT {r_rtt:.1} ms) / 2)"),
        )
    } else if let Some(hs_srtt) = hs.map(|s| s.srtt_ms).filter(|v| *v > 0.0) {
        (
            Some(hs_srtt / 2.0),
            format!("Host video ACK SRTT one-way estimate ({hs_srtt:.1} ms / 2)"),
        )
    } else {
        (None, "Network RTT unavailable".to_string())
    };

    let flow_send_avg = hs.and_then(|s| match (s.flow_wait_ms, s.send_queue_ms) {
        (Some(f), Some(q)) => Some(f + q),
        (Some(f), None) => Some(f),
        (None, Some(q)) => Some(q),
        (None, None) => None,
    });

    let mut stages = Vec::new();
    stages.push(LatencyStage {
        id: "host_capture".into(),
        label: "Host Capture Wait".into(),
        avg_ms: hs.and_then(|s| s.capture_wait_ms),
        max_ms: hs.and_then(|s| s.capture_wait_max_ms),
        share_pct: 0.0,
        detail: "Time from desktop frame capture to encoder intake".into(),
    });
    stages.push(LatencyStage {
        id: "host_encode".into(),
        label: "Host Video Encode".into(),
        avg_ms: hs.and_then(|s| s.encode_ms),
        max_ms: hs.and_then(|s| s.encode_max_ms),
        share_pct: 0.0,
        detail: hs
            .and_then(|s| {
                s.encoder_name.as_ref().map(|n| {
                    let mode = match s.hardware {
                        Some(true) => "HW",
                        Some(false) => "SW",
                        None => "Unknown",
                    };
                    format!("{} ({mode}, {})", n, s.codec.as_deref().unwrap_or("-"))
                })
            })
            .unwrap_or_else(|| "Encoder duration per frame".into()),
    });
    stages.push(LatencyStage {
        id: "host_pacing_queue".into(),
        label: "Host Pacing & Send Queue".into(),
        avg_ms: flow_send_avg,
        max_ms: hs.and_then(|s| s.flow_wait_max_ms),
        share_pct: 0.0,
        detail: hs
            .map(|s| {
                format!(
                    "Inflight {} frames / {} KB (window {} KB)",
                    s.inflight_frames,
                    s.inflight_bytes / 1024,
                    s.window_bytes / 1024
                )
            })
            .unwrap_or_else(|| "Flow window & QUIC write queue wait".into()),
    });
    stages.push(LatencyStage {
        id: "network_one_way".into(),
        label: "Network Propagation (~1/2 RTT)".into(),
        avg_ms: network_one_way_ms,
        max_ms: None,
        share_pct: 0.0,
        detail: network_detail,
    });
    stages.push(LatencyStage {
        id: "ctrl_reorder".into(),
        label: "Controller Reorder / Jitter Buffer".into(),
        avg_ms: cs.map(|s| s.reorder_wait_avg_ms),
        max_ms: cs.map(|s| s.reorder_wait_max_ms),
        share_pct: 0.0,
        detail: cs
            .map(|s| {
                format!(
                    "Held {} frames ({} KB), lostReports={}, skipped={}",
                    s.held_frames,
                    s.held_bytes / 1024,
                    s.lost_reports,
                    s.skipped_frames
                )
            })
            .unwrap_or_else(|| "Multi-path reorder & gap wait".into()),
    });
    stages.push(LatencyStage {
        id: "ctrl_decode".into(),
        label: "Controller WebCodecs Decode".into(),
        avg_ms: cf.and_then(|f| f.decode_ms),
        max_ms: cf.and_then(|f| f.decode_max_ms),
        share_pct: 0.0,
        detail: cf
            .and_then(|f| f.decode_queue_size.map(|q| format!("decodeQueueSize={q}")))
            .unwrap_or_else(|| "VideoDecoder output latency".into()),
    });
    stages.push(LatencyStage {
        id: "ctrl_av_sync".into(),
        label: "Controller A/V Sync Hold".into(),
        avg_ms: cf.and_then(|f| {
            if f.av_sync_enabled == Some(true) {
                f.av_sync_video_delay_ms
            } else {
                None
            }
        }),
        max_ms: None,
        share_pct: 0.0,
        detail: cf
            .map(|f| {
                if f.av_sync_enabled == Some(true) {
                    format!(
                        "A/V sync ON (extraAudio={:.1} ms, skew={})",
                        f.av_sync_extra_audio_ms.unwrap_or(0.0),
                        f.av_sync_skew_ms
                            .map(|v| format!("{v:.1} ms"))
                            .unwrap_or_else(|| "-".into())
                    )
                } else {
                    "A/V sync disabled (0 ms added delay)".into()
                }
            })
            .unwrap_or_else(|| "Audio/video timestamp alignment delay".into()),
    });
    stages.push(LatencyStage {
        id: "ctrl_render".into(),
        label: "Controller Canvas Render".into(),
        avg_ms: cf.and_then(|f| f.render_ms),
        max_ms: None,
        share_pct: 0.0,
        detail: cf
            .and_then(|f| f.enhance_level.as_ref().map(|e| format!("enhance={e}")))
            .unwrap_or_else(|| "Canvas draw & sharpen pass".into()),
    });

    let sum: f64 = stages.iter().filter_map(|s| s.avg_ms).sum();
    let any_stage = stages.iter().any(|s| s.avg_ms.is_some());
    let estimated_total_ms = any_stage.then_some(sum);
    if sum > 0.0 {
        for s in &mut stages {
            if let Some(v) = s.avg_ms {
                s.share_pct = (v * 100.0 / sum).clamp(0.0, 100.0);
            }
        }
    }

    let bottleneck_stage = stages
        .iter()
        .filter_map(|s| s.avg_ms.map(|v| (s.label.clone(), v)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .filter(|(_, v)| *v > 0.5)
        .map(|(l, _)| l);

    let direct_vs_relay_diff_ms = match (direct_rtt, relay_total_rtt) {
        (Some(d), Some(r)) => Some(r - d),
        _ => None,
    };

    LatencyBreakdown {
        stages,
        estimated_total_ms,
        network_one_way_ms,
        direct_vs_relay_diff_ms,
        bottleneck_stage,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_findings(
    session: &SessionDebugMeta,
    endpoints: &EndpointSummary,
    center: &CenterSignalingDebug,
    relay: Option<&RelaySessionDebug>,
    relay_error: Option<&str>,
    host: Option<&HostSessionDebug>,
    host_error: Option<&str>,
    ctrl: Option<&ControllerSessionDebug>,
    ctrl_error: Option<&str>,
    latency_matrix: &[RelayNodeMatrixEntry],
    breakdown: &LatencyBreakdown,
) -> Vec<DiagnosticFinding> {
    let mut findings = Vec::new();

    if host.is_none() || ctrl.is_none() || (session.routed_to_edge && !session.center_activated && relay.is_none()) {
        let mut missing = Vec::new();
        if host.is_none() {
            missing.push(format!("Host ({})", host_error.unwrap_or("no reply")));
        }
        if ctrl.is_none() {
            missing.push(format!("Controller ({})", ctrl_error.unwrap_or("no reply")));
        }
        if session.routed_to_edge && !session.center_activated && relay.is_none() {
            missing.push(format!("Edge Relay ({})", relay_error.unwrap_or("no reply")));
        }
        findings.push(DiagnosticFinding {
            severity: "warning",
            code: "PARTIAL_TELEMETRY".into(),
            title: "Incomplete peer telemetry".into(),
            detail: format!("One or more peers did not return full debug state: {}.", missing.join("; ")),
            suggestion: "Ensure clients run the latest version or check if signaling stream is saturated.".into(),
        });
    }

    // Check relay fallback / direct failure
    if endpoints.effective_media_path != "direct" {
        if endpoints.host_socks5_proxy == Some(true) || endpoints.controller_socks5_proxy == Some(true) {
            findings.push(DiagnosticFinding {
                severity: "warning",
                code: "DIRECT_DISABLED_PROXY".into(),
                title: "Media relayed due to SOCKS5 proxy".into(),
                detail: format!(
                    "SOCKS5 proxy active (host={}, controller={}), which disables direct P2P UDP hole punching.",
                    endpoints.host_socks5_proxy.unwrap_or(false),
                    endpoints.controller_socks5_proxy.unwrap_or(false)
                ),
                suggestion: "Disable SOCKS5 proxy for direct LAN/WAN UDP P2P if low latency is critical.".into(),
            });
        } else if let Some(h) = host {
            let host_sym = endpoints
                .host_nat_type
                .as_deref()
                .is_some_and(|t| t.starts_with("symmetric"));
            let ctrl_sym = endpoints
                .controller_nat_type
                .as_deref()
                .is_some_and(|t| t.starts_with("symmetric"));
            if host_sym && ctrl_sym {
                findings.push(DiagnosticFinding {
                    severity: "info",
                    code: "DUAL_SYMMETRIC_NAT".into(),
                    title: "Both peers are behind symmetric NAT".into(),
                    detail: format!(
                        "Host natType={:?} and Controller natType={:?} both randomize/shift external UDP ports across destinations, preventing direct hole punching without port mapping or IPv6.",
                        endpoints.host_nat_type, endpoints.controller_nat_type
                    ),
                    suggestion: "Enable UPnP/NAT-PMP/PCP on at least one router, enable IPv6, or use the lowest-RTT edge relay node.".into(),
                });
            }
            let state = h.direct.state.as_str();
            let reason = if let (Some(dr), Some(rr)) = (h.direct.selector_direct_rtt_ms, h.direct.selector_relay_rtt_ms)
                && dr > rr
            {
                format!(
                    "Selector measured direct RTT ({dr:.1} ms) slower than relay RTT ({rr:.1} ms), so relay path was preferred."
                )
            } else {
                format!(
                    "Direct P2P state='{}', round={}, failures={}, hostNat={:?}, ctrlNat={:?}, prflx=({}/{}), hostObserved={:?}, ctrlObserved={:?}.",
                    state,
                    h.direct.round,
                    h.direct.failures,
                    endpoints.host_nat_type,
                    endpoints.controller_nat_type,
                    h.direct.prflx_discovered,
                    ctrl.map_or(0, |c| c.prflx_discovered),
                    endpoints.host_observed_addr,
                    endpoints.controller_observed_addr
                )
            };
            findings.push(DiagnosticFinding {
                severity: if h.direct.failures > 0 || state != "starting" { "warning" } else { "info" },
                code: "MEDIA_RELAYED".into(),
                title: "Media traffic is taking the Relay path instead of Direct P2P".into(),
                detail: reason,
                suggestion: "Check strict/symmetric NAT, UDP firewall rules, or compare direct vs relay RTT in the latency breakdown.".into(),
            });
        }
    }

    // Detect TUN/VPN or Fake-IP proxy interference on Host and Controller
    let relay_pub_is_fake = endpoints
        .relay_public_addr
        .as_deref()
        .is_some_and(is_fake_or_tun_addr_str);
    let max_inflation_for = |legs: &[Option<&QuicLinkStats>]| -> f64 {
        legs.iter()
            .flatten()
            .filter(|q| q.min_rtt_ms > 0.0)
            .map(|q| (q.rtt_ms - q.min_rtt_ms).max(0.0))
            .fold(0.0_f64, f64::max)
    };
    if let Some(h) = host {
        let explicit = h.tun_detected == Some(true);
        let fake_local = h.direct.local_candidates.iter().any(|a| is_fake_or_tun_addr_str(a));
        let fake_relay = !relay_pub_is_fake
            && h.relay_quic
                .as_ref()
                .and_then(|q| q.remote_addr.as_deref())
                .is_some_and(is_fake_or_tun_addr_str);
        let fake_direct = h
            .direct
            .direct_peer_addr
            .as_deref()
            .is_some_and(is_fake_or_tun_addr_str);
        if explicit || fake_local || fake_relay || fake_direct {
            let active_kind = if endpoints.effective_media_path == "direct" {
                h.direct.active_direct_kind.as_deref()
            } else {
                h.signaling_path_kind.as_deref()
            };
            let bypassed = h.tun_bypass_status.as_deref() == Some("ready")
                && active_kind == Some("physical_bypass")
                && !fake_relay
                && !fake_direct;
            let inflation = max_inflation_for(&[
                h.direct.direct_quic.as_ref(),
                h.relay_quic.as_ref(),
                Some(&center.host_quic),
            ]);
            findings.push(DiagnosticFinding {
                severity: if bypassed {
                    "info"
                } else if inflation > 100.0 {
                    "critical"
                } else {
                    "warning"
                },
                code: "TUN_PROXY_DETECTED".into(),
                title: if bypassed {
                    "Host TUN/VPN detected (bypassed via physical uplink)".into()
                } else {
                    "Host TUN/VPN or Fake-IP proxy detected on active path".into()
                },
                detail: format!(
                    "tunDetected={:?}, tunIface={:?}, physicalUplink={:?}, bypassStatus={:?}, sigKind={:?}, activeDirectKind={:?}, fakeIndicators(local={}, relay={}, direct={}), maxInflation={:.1} ms.",
                    h.tun_detected,
                    h.tun_iface,
                    h.physical_uplink,
                    h.tun_bypass_status,
                    h.signaling_path_kind,
                    h.direct.active_direct_kind,
                    fake_local,
                    fake_relay,
                    fake_direct,
                    inflation
                ),
                suggestion: if bypassed {
                    "This local path uses the physical uplink. Check both activeDirectKind values and altDirect before assuming end-to-end bypass or standby availability.".into()
                } else {
                    "Enable Smart TUN Routing in Proxy settings, or add peer/relay IPs to TUN DIRECT rules (UDP traffic inside Fake-IP TUN suffers severe queuing bloat).".into()
                },
            });
        }
    }
    if let Some(c) = ctrl {
        let explicit = c.tun_detected == Some(true);
        let fake_local = c.local_candidates.iter().any(|a| is_fake_or_tun_addr_str(a));
        let fake_relay = !relay_pub_is_fake
            && c.relay_quic
                .as_ref()
                .and_then(|q| q.remote_addr.as_deref())
                .is_some_and(is_fake_or_tun_addr_str);
        let fake_direct = c
            .direct_peer_addr
            .as_deref()
            .is_some_and(is_fake_or_tun_addr_str);
        if explicit || fake_local || fake_relay || fake_direct {
            let active_kind = if endpoints.effective_media_path == "direct" {
                c.active_direct_kind.as_deref()
            } else {
                c.signaling_path_kind.as_deref()
            };
            let bypassed = c.tun_bypass_status.as_deref() == Some("ready")
                && active_kind == Some("physical_bypass")
                && !fake_relay
                && !fake_direct;
            let inflation = max_inflation_for(&[
                c.direct_quic.as_ref(),
                c.relay_quic.as_ref(),
                Some(&center.controller_quic),
            ]);
            findings.push(DiagnosticFinding {
                severity: if bypassed {
                    "info"
                } else if inflation > 100.0 {
                    "critical"
                } else {
                    "warning"
                },
                code: "TUN_PROXY_DETECTED".into(),
                title: if bypassed {
                    "Controller TUN/VPN detected (bypassed via physical uplink)".into()
                } else {
                    "Controller TUN/VPN or Fake-IP proxy detected on active path".into()
                },
                detail: format!(
                    "tunDetected={:?}, tunIface={:?}, physicalUplink={:?}, bypassStatus={:?}, sigKind={:?}, activeDirectKind={:?}, fakeIndicators(local={}, relay={}, direct={}), maxInflation={:.1} ms.",
                    c.tun_detected,
                    c.tun_iface,
                    c.physical_uplink,
                    c.tun_bypass_status,
                    c.signaling_path_kind,
                    c.active_direct_kind,
                    fake_local,
                    fake_relay,
                    fake_direct,
                    inflation
                ),
                suggestion: if bypassed {
                    "This local path uses the physical uplink. Check both activeDirectKind values and altDirect before assuming end-to-end bypass or standby availability.".into()
                } else {
                    "Enable Smart TUN Routing in Proxy settings, or bypass UDP/Fake-IP hijacking in the VPN/TUN client for direct P2P & relay traffic.".into()
                },
            });
        }
    }

    // Inspect all QUIC legs for packet loss, queuing delay, congestion, blocked frames
    let mut quic_legs: Vec<(&str, &QuicLinkStats)> = vec![
        ("Center↔Host (signaling)", &center.host_quic),
        ("Center↔Controller (signaling)", &center.controller_quic),
    ];
    if let Some(r) = relay
        && r.is_edge
    {
        if let Some(ref q) = r.host_quic {
            quic_legs.push(("Relay↔Host", q));
        }
        if let Some(ref q) = r.ctrl_quic {
            quic_legs.push(("Relay↔Controller", q));
        }
    }
    if let Some(h) = host {
        if let Some(ref q) = h.relay_quic {
            quic_legs.push(("Host→Relay", q));
        }
        if let Some(ref q) = h.direct.direct_quic {
            quic_legs.push(("Host↔Ctrl Direct", q));
        }
        if let Some(ref q) = h.direct.alt_direct_quic {
            quic_legs.push(("Host↔Ctrl Direct Alt", q));
        }
    }
    if let Some(c) = ctrl {
        if let Some(ref q) = c.relay_quic {
            quic_legs.push(("Controller→Relay", q));
        }
        if let Some(ref q) = c.direct_quic {
            quic_legs.push(("Controller↔Host Direct", q));
        }
        if let Some(ref q) = c.alt_direct_quic {
            quic_legs.push(("Controller↔Host Direct Alt", q));
        }
    }

    for (leg, q) in quic_legs {
        if q.loss_pct >= 1.0 && q.sent_packets >= 20 {
            findings.push(DiagnosticFinding {
                severity: if q.loss_pct >= 3.0 { "critical" } else { "warning" },
                code: "QUIC_PACKET_LOSS".into(),
                title: format!("Packet loss detected on {leg}"),
                detail: format!(
                    "{leg} ({:?} -> {:?}) lost {}/{} packets ({:.2}%), congestionEvents={}.",
                    q.local_addr.as_deref().unwrap_or("-"),
                    q.remote_addr.as_deref().unwrap_or("-"),
                    q.lost_packets,
                    q.sent_packets,
                    q.loss_pct,
                    q.congestion_events
                ),
                suggestion: "High UDP packet loss forces QUIC retransmissions, stalls video reference chains, and triggers keyframe recovery.".into(),
            });
        }
        if q.rtt_ms - q.min_rtt_ms > 35.0 && q.min_rtt_ms > 0.0 {
            findings.push(DiagnosticFinding {
                severity: if q.rtt_ms - q.min_rtt_ms > 80.0 { "critical" } else { "warning" },
                code: "QUIC_BUFFERBLOAT".into(),
                title: format!("Queuing delay / RTT spike on {leg}"),
                detail: format!(
                    "{leg} smoothed RTT is {:.1} ms vs baseline minRTT {:.1} ms (+{:.1} ms queuing inflation).",
                    q.rtt_ms,
                    q.min_rtt_ms,
                    q.rtt_ms - q.min_rtt_ms
                ),
                suggestion: "Link bufferbloat or Wi-Fi contention is inflating RTT well above base propagation latency.".into(),
            });
        }
        if q.black_holes_detected > 0 || q.data_blocked > 0 || q.stream_data_blocked > 0 {
            findings.push(DiagnosticFinding {
                severity: "warning",
                code: "QUIC_FLOW_BLOCKED".into(),
                title: format!("QUIC flow/PMTUD pressure on {leg}"),
                detail: format!(
                    "{leg}: dataBlocked={}, streamDataBlocked={}, streamsBlockedUni={}, blackHolesDetected={}.",
                    q.data_blocked, q.stream_data_blocked, q.streams_blocked_uni, q.black_holes_detected
                ),
                suggestion: "Check MTU blackholes or congested QUIC send windows on this leg.".into(),
            });
        }
    }

    // Host stream diagnostics
    if let Some(h) = host {
        if h.awdl_active == Some(true) {
            findings.push(DiagnosticFinding {
                severity: "warning",
                code: "MAC_AWDL_ACTIVE".into(),
                title: "macOS AWDL is sharing the Wi-Fi radio".into(),
                detail: "Host reported active AWDL (AirDrop/AirPlay/Sidecar), causing periodic Wi-Fi channel-switch latency spikes.".into(),
                suggestion: "Disable AirDrop/Handoff temporarily or switch Mac host to Ethernet.".into(),
            });
        }
        for s in &h.streams {
            if s.hardware == Some(false) && s.encode_ms.is_some_and(|v| v > 15.0) {
                findings.push(DiagnosticFinding {
                    severity: "warning",
                    code: "SLOW_SOFTWARE_ENCODE".into(),
                    title: format!("Slow software video encoding on stream {}", s.stream),
                    detail: format!(
                        "Stream {} using software encoder '{}' ({}) averages {:.1} ms/frame (max {:.1} ms).",
                        s.stream,
                        s.encoder_name.as_deref().unwrap_or("unknown"),
                        s.codec.as_deref().unwrap_or("-"),
                        s.encode_ms.unwrap_or(0.0),
                        s.encode_max_ms.unwrap_or(0.0)
                    ),
                    suggestion: "Switch codec/settings to a hardware-accelerated encoder (H.264/HEVC HW) or lower resolution/FPS.".into(),
                });
            } else if s.encode_ms.is_some_and(|v| v > 22.0) {
                findings.push(DiagnosticFinding {
                    severity: "warning",
                    code: "SLOW_ENCODE".into(),
                    title: format!("High encode time on stream {}", s.stream),
                    detail: format!(
                        "Encode avg {:.1} ms (max {:.1} ms) at {}x{}.",
                        s.encode_ms.unwrap_or(0.0),
                        s.encode_max_ms.unwrap_or(0.0),
                        s.width,
                        s.height
                    ),
                    suggestion: "Reduce capture resolution (`maxShort`) or check host GPU/CPU load.".into(),
                });
            }
            if s.ack_stalled || s.flow_wait_ms.is_some_and(|v| v > 10.0) || s.queue_delay_ms.is_some_and(|v| v > 25.0) {
                findings.push(DiagnosticFinding {
                    severity: if s.ack_stalled { "critical" } else { "warning" },
                    code: "HOST_FLOW_BACKPRESSURE".into(),
                    title: format!("Host pacing / ACK backpressure on stream {}", s.stream),
                    detail: format!(
                        "ackStalled={}, recovering={}, flowWait={:.1} ms, queueDelay={:.1} ms, inflight={}/{} KB, bitrate={} / {} kbps.",
                        s.ack_stalled,
                        s.recovering,
                        s.flow_wait_ms.unwrap_or(0.0),
                        s.queue_delay_ms.unwrap_or(0.0),
                        s.inflight_bytes / 1024,
                        s.window_bytes / 1024,
                        s.applied_bitrate_kbps,
                        s.target_bitrate_kbps
                    ),
                    suggestion: "Network throughput cannot drain the current bitrate fast enough; enable adaptive bitrate or lower target bitrate.".into(),
                });
            }
        }
    }

    // Controller diagnostics
    if let Some(c) = ctrl {
        if let (Some(app_rtt), Some(app_min)) = (c.app_rtt_ms, c.app_min_rtt_ms)
            && app_rtt - app_min > 40.0
        {
            findings.push(DiagnosticFinding {
                severity: "warning",
                code: "APP_RTT_JITTER".into(),
                title: "High E2E Ping/Pong jitter above baseline".into(),
                detail: format!(
                    "App RTT avg={app_rtt:.1} ms vs min={app_min:.1} ms, jitter={:.1} ms.",
                    c.app_jitter_ms.unwrap_or(0.0)
                ),
                suggestion: "Check wireless link quality, relay load, or cross-traffic congestion.".into(),
            });
        }
        if c.stall_pct >= 2.0 {
            findings.push(DiagnosticFinding {
                severity: if c.stall_pct >= 8.0 { "critical" } else { "warning" },
                code: "CONTROLLER_STALLS".into(),
                title: format!("Controller experiencing frame stalls ({:.1}%)", c.stall_pct),
                detail: format!(
                    "stallPct={:.1}%, skippedFrames={}/{}.",
                    c.stall_pct, c.skipped_frames, c.total_frames
                ),
                suggestion: "Inspect QUIC loss and reorder wait times; network drops are stalling video frame delivery.".into(),
            });
        }
        for s in &c.streams {
            if s.reorder_wait_avg_ms > 12.0 || s.held_frames > 1 {
                findings.push(DiagnosticFinding {
                    severity: "warning",
                    code: "REORDER_DELAY".into(),
                    title: format!("High frame reorder/jitter wait on stream {}", s.stream),
                    detail: format!(
                        "reorderWait avg={:.1} ms (max {:.1} ms), heldFrames={}, lostReports={}, keyframeRequests={}.",
                        s.reorder_wait_avg_ms,
                        s.reorder_wait_max_ms,
                        s.held_frames,
                        s.lost_reports,
                        s.keyframe_requests
                    ),
                    suggestion: "Multi-path arrival skew or lost packets are holding frames in the controller merge buffer.".into(),
                });
            }
        }
        if let Some(ref fe) = c.frontend {
            if fe.decode_queue_size.is_some_and(|q| q >= 3) || fe.decode_ms.is_some_and(|v| v > 15.0) {
                findings.push(DiagnosticFinding {
                    severity: "warning",
                    code: "DECODER_LAG".into(),
                    title: "Controller WebCodecs decoder lagging".into(),
                    detail: format!(
                        "decodeMs={:.1} ms (max {:.1} ms), decodeQueueSize={}.",
                        fe.decode_ms.unwrap_or(0.0),
                        fe.decode_max_ms.unwrap_or(0.0),
                        fe.decode_queue_size.unwrap_or(0)
                    ),
                    suggestion: "Check hardware decode support on the controller GPU or switch codec (e.g., H.264 instead of AV1/HEVC software decode).".into(),
                });
            }
            if fe.render_ms.is_some_and(|v| v > 8.0) {
                findings.push(DiagnosticFinding {
                    severity: "warning",
                    code: "RENDER_SLOW".into(),
                    title: "Slow canvas render / image enhancement".into(),
                    detail: format!(
                        "renderMs={:.1} ms with enhanceLevel='{}'.",
                        fe.render_ms.unwrap_or(0.0),
                        fe.enhance_level.as_deref().unwrap_or("off")
                    ),
                    suggestion: "Disable or lower Client-side video sharpening/enhancement level.".into(),
                });
            }
            if fe.av_sync_enabled == Some(true) && fe.av_sync_video_delay_ms.is_some_and(|v| v > 30.0) {
                findings.push(DiagnosticFinding {
                    severity: "info",
                    code: "AV_SYNC_DELAY".into(),
                    title: "A/V sync is intentionally delaying video frames".into(),
                    detail: format!(
                        "A/V sync adds {:.1} ms video buffer delay (extraAudio={:.1} ms) to align with audio playback.",
                        fe.av_sync_video_delay_ms.unwrap_or(0.0),
                        fe.av_sync_extra_audio_ms.unwrap_or(0.0)
                    ),
                    suggestion: "Turn off A/V Sync in settings for minimum visual/input latency when gaming or controlling desktop.".into(),
                });
            }
            if fe.ws_rtt_ms.is_some_and(|v| v > 10.0) {
                findings.push(DiagnosticFinding {
                    severity: "warning",
                    code: "LOCAL_WS_LAG".into(),
                    title: "High local UI <-> console WebSocket RTT".into(),
                    detail: format!("wsRttMs={:.1} ms between browser/Tauri webview and console process.", fe.ws_rtt_ms.unwrap_or(0.0)),
                    suggestion: "High CPU load or browser tab background throttling may be delaying local UI IPC.".into(),
                });
            }
        }
    }

    if session.guest_throttled {
        findings.push(DiagnosticFinding {
            severity: "warning",
            code: "GUEST_THROTTLED".into(),
            title: "Guest relay bandwidth cap is active".into(),
            detail: format!(
                "Both peers are unauthenticated guests; relay rate capped at {} kbps.",
                session
                    .throttle_kbps
                    .map(|k| k.to_string())
                    .unwrap_or_else(|| "configured limit".into())
            ),
            suggestion: "Sign in on either peer or adjust guest relay bandwidth limit in Admin Settings.".into(),
        });
    }

    // Check if another relay node has substantially lower combined RTT
    if endpoints.effective_media_path != "direct" {
        let selected_combined = latency_matrix
            .iter()
            .find(|e| e.selected)
            .and_then(|e| e.combined_cost_ms);
        let best_alt = latency_matrix
            .iter()
            .filter(|e| !e.selected && e.combined_cost_ms.is_some())
            .min_by_key(|e| e.combined_cost_ms);
        if let (Some(sel), Some(best)) = (selected_combined, best_alt)
            && let Some(best_cost) = best.combined_cost_ms
            && best_cost.saturating_add(25) < sel
        {
            findings.push(DiagnosticFinding {
                severity: "warning",
                code: "SUBOPTIMAL_RELAY".into(),
                title: format!("Lower-cost relay node available: {}", best.node_id),
                detail: format!(
                    "Current node has {} ms combined probe cost vs '{}' ({}, {}) at {} ms (host RTT {:?}, ctrl RTT {:?}).",
                    sel,
                    best.node_id,
                    best.node_name,
                    best.region,
                    best_cost,
                    best.host_rtt_ms,
                    best.ctrl_rtt_ms
                ),
                suggestion: "Check preferred relay node overrides or probe freshness; automatic scheduling also considers loss, load and node weights.".into(),
            });
        }
    }

    if findings.is_empty() {
        let total_note = breakdown
            .estimated_total_ms
            .map(|t| format!("Estimated pipeline E2E latency is {t:.1} ms."))
            .unwrap_or_else(|| "All active metrics are within nominal thresholds.".into());
        findings.push(DiagnosticFinding {
            severity: "info",
            code: "HEALTHY".into(),
            title: "No abnormal bottlenecks detected".into(),
            detail: total_note,
            suggestion: "Check individual stage timings below if fine-tuning latency further.".into(),
        });
    }

    findings
}

fn fmt_opt_f64(v: Option<f64>, unit: &str) -> String {
    match v {
        Some(n) => format!("{n:.1}{unit}"),
        None => "-".to_string(),
    }
}

fn push_quic_row(out: &mut String, label: &str, q: &QuicLinkStats) {
    let _ = writeln!(
        out,
        "| {label} | {} | {} | {:.1} / {:.1} | {:.2}% ({}/{}) | {} KB | {} | {} | {}/{}/{} | {} |",
        q.local_addr.as_deref().unwrap_or("-"),
        q.remote_addr.as_deref().unwrap_or("-"),
        q.rtt_ms,
        q.min_rtt_ms,
        q.loss_pct,
        q.lost_packets,
        q.sent_packets,
        q.cwnd_bytes / 1024,
        q.current_mtu,
        q.congestion_events,
        q.data_blocked,
        q.stream_data_blocked,
        q.streams_blocked_uni,
        q.black_holes_detected,
    );
}

pub(crate) fn build_ai_report(r: &SessionDebugResponse) -> String {
    let mut out = String::with_capacity(4096);
    let _ = writeln!(out, "# Airhand Session Full-Chain Latency Diagnostic Report");
    let _ = writeln!(
        out,
        "- Generated: `{}` (unix `{}`) in **{} ms**",
        r.collected_at_iso, r.collected_at, r.collection_ms
    );
    let _ = writeln!(
        out,
        "- Session ID: `{}` | Duration: `{}s` | Path Mode: `{}` | RoutedToEdge: `{}` | CenterFallback: `{}`",
        r.session.session_id,
        r.session.duration_secs,
        r.session.path_mode,
        r.session.routed_to_edge,
        r.session.center_activated
    );
    let _ = writeln!(
        out,
        "- Host: `{}` (code `{:06}`, os `{}`, ip `{}`)",
        r.session.host_name, r.session.host_code, r.session.host_os, r.session.host_ip
    );
    let _ = writeln!(
        out,
        "- Controller: `{}` (user `{:?}`, ip `{}`)",
        r.session.controller_name,
        r.session.controller_username,
        r.session.controller_ip
    );
    let _ = writeln!(
        out,
        "- Auth / Policy: sameAccount=`{}`, guestThrottled=`{}`, throttleKbps=`{:?}`, relayBytes=`{}`, fileBytes=`{}`, currentBps=`{}`",
        r.session.same_account,
        r.session.guest_throttled,
        r.session.throttle_kbps,
        r.session.relay_bytes,
        r.session.file_bytes,
        r.session.current_bps
    );
    let _ = writeln!(
        out,
        "- Probe Status: Center=OK | Relay={} | Host={} ({} ms) | Controller={} ({} ms)",
        if r.relay.is_some() {
            "OK".to_string()
        } else {
            format!("ERR({})", r.relay_error.as_deref().unwrap_or("none"))
        },
        if r.host.is_some() {
            "OK".to_string()
        } else {
            format!("ERR({})", r.host_error.as_deref().unwrap_or("none"))
        },
        r.host_probe_ms.unwrap_or(0),
        if r.controller.is_some() {
            "OK".to_string()
        } else {
            format!("ERR({})", r.controller_error.as_deref().unwrap_or("none"))
        },
        r.controller_probe_ms.unwrap_or(0),
    );
    out.push('\n');

    // Network Topology & Full IPs
    let _ = writeln!(out, "## 1. Network Topology & IP Endpoints");
    let _ = writeln!(out, "```text");
    let host_sig_kind = r
        .host
        .as_ref()
        .and_then(|h| h.signaling_path_kind.as_deref());
    let _ = writeln!(
        out,
        "[Host: {}] public_ip={} sig_remote={} sig_local={}{}",
        r.session.host_name,
        r.endpoints.host_public_ip,
        r.endpoints.host_signaling_remote,
        r.endpoints.host_signaling_local.as_deref().unwrap_or("-"),
        host_sig_kind
            .map(|k| format!(" sig_kind={k}"))
            .unwrap_or_default()
    );
    let _ = writeln!(
        out,
        "   NAT observed={:?} | local_candidates={:?} | socks5_proxy={:?}",
        r.endpoints.host_observed_addr,
        r.endpoints.host_local_candidates,
        r.endpoints.host_socks5_proxy
    );
    if let Some(ref h) = r.host
        && (h.tun_detected.is_some()
            || h.tun_iface.is_some()
            || h.physical_uplink.is_some()
            || h.tun_bypass_status.is_some())
    {
        let _ = writeln!(
            out,
            "   TUN detected={:?} | iface={:?} | physical_uplink={:?} | bypass_status={:?}",
            h.tun_detected, h.tun_iface, h.physical_uplink, h.tun_bypass_status
        );
    }
    if r.endpoints.effective_media_path == "direct" {
        let active_kind = r
            .host
            .as_ref()
            .and_then(|h| h.direct.active_direct_kind.as_deref())
            .or_else(|| {
                r.controller
                    .as_ref()
                    .and_then(|c| c.active_direct_kind.as_deref())
            });
        let _ = writeln!(
            out,
            "   ===[DIRECT P2P QUIC]===> peer={}{} (hostRTT={}, ctrlRTT={})",
            r.endpoints.host_direct_peer_addr.as_deref().unwrap_or("-"),
            active_kind
                .map(|k| format!(" kind={k}"))
                .unwrap_or_default(),
            fmt_opt_f64(
                r.host
                    .as_ref()
                    .and_then(|h| h.direct.direct_quic.as_ref().map(|q| q.rtt_ms)),
                " ms"
            ),
            fmt_opt_f64(
                r.controller
                    .as_ref()
                    .and_then(|c| c.direct_quic.as_ref().map(|q| q.rtt_ms)),
                " ms"
            ),
        );
        let alt_peer = r
            .host
            .as_ref()
            .and_then(|h| h.direct.alt_direct_peer_addr.as_deref())
            .or_else(|| {
                r.controller
                    .as_ref()
                    .and_then(|c| c.alt_direct_peer_addr.as_deref())
            });
        let alt_kind = r
            .host
            .as_ref()
            .and_then(|h| h.direct.alt_direct_kind.as_deref())
            .or_else(|| {
                r.controller
                    .as_ref()
                    .and_then(|c| c.alt_direct_kind.as_deref())
            });
        if alt_peer.is_some() || alt_kind.is_some() {
            let _ = writeln!(
                out,
                "   ===[DIRECT ALT STANDBY QUIC]===> peer={} kind={} (hostRTT={}, ctrlRTT={})",
                alt_peer.unwrap_or("-"),
                alt_kind.unwrap_or("-"),
                fmt_opt_f64(
                    r.host
                        .as_ref()
                        .and_then(|h| h.direct.alt_direct_quic.as_ref().map(|q| q.rtt_ms)),
                    " ms"
                ),
                fmt_opt_f64(
                    r.controller
                        .as_ref()
                        .and_then(|c| c.alt_direct_quic.as_ref().map(|q| q.rtt_ms)),
                    " ms"
                ),
            );
        }
    }
    let _ = writeln!(
        out,
        "   ---[RELAY: {} ({}, region={}, pub={})]---> host_addr={} | ctrl_addr={}",
        r.endpoints.relay_node_name,
        r.endpoints.relay_node_id.as_deref().unwrap_or("-"),
        if r.endpoints.relay_region.is_empty() {
            "-"
        } else {
            &r.endpoints.relay_region
        },
        r.endpoints.relay_public_addr.as_deref().unwrap_or("-"),
        r.endpoints.relay_host_addr.as_deref().unwrap_or("-"),
        r.endpoints.relay_ctrl_addr.as_deref().unwrap_or("-"),
    );
    let ctrl_sig_kind = r
        .controller
        .as_ref()
        .and_then(|c| c.signaling_path_kind.as_deref());
    let _ = writeln!(
        out,
        "[Controller: {}] public_ip={} sig_remote={} sig_local={}{}",
        r.session.controller_name,
        r.endpoints.controller_public_ip,
        r.endpoints.controller_signaling_remote,
        r.endpoints.controller_signaling_local.as_deref().unwrap_or("-"),
        ctrl_sig_kind
            .map(|k| format!(" sig_kind={k}"))
            .unwrap_or_default()
    );
    let _ = writeln!(
        out,
        "   NAT observed={:?} | local_candidates={:?} | direct_peer={:?} | socks5_proxy={:?}",
        r.endpoints.controller_observed_addr,
        r.endpoints.controller_local_candidates,
        r.endpoints.controller_direct_peer_addr,
        r.endpoints.controller_socks5_proxy
    );
    if let Some(ref c) = r.controller
        && (c.tun_detected.is_some()
            || c.tun_iface.is_some()
            || c.physical_uplink.is_some()
            || c.tun_bypass_status.is_some())
    {
        let _ = writeln!(
            out,
            "   TUN detected={:?} | iface={:?} | physical_uplink={:?} | bypass_status={:?}",
            c.tun_detected, c.tun_iface, c.physical_uplink, c.tun_bypass_status
        );
    }
    let _ = writeln!(out, "```\n");

    // Automated findings
    let _ = writeln!(out, "## 2. Automated Bottleneck Findings");
    for f in &r.findings {
        let _ = writeln!(
            out,
            "- **[{}]** `{}` — {}: {} (*Suggestion*: {})",
            f.severity.to_ascii_uppercase(),
            f.code,
            f.title,
            f.detail,
            f.suggestion
        );
    }
    out.push('\n');

    // E2E Breakdown
    let _ = writeln!(out, "## 3. End-to-End Latency Breakdown (Glass-to-Glass Estimate)");
    let direct_vs_relay = match r.breakdown.direct_vs_relay_diff_ms {
        Some(d) if d >= 0.0 => format!("Direct saves {d:.1} ms vs Relay"),
        Some(d) => format!("Direct +{:.1} ms slower than Relay", -d),
        None => "-".to_string(),
    };
    let _ = writeln!(
        out,
        "- Estimated Total E2E: **{}** | Network One-Way (~1/2 RTT): **{}** | Bottleneck Stage: **{}** | Direct vs Relay: **{}**",
        fmt_opt_f64(r.breakdown.estimated_total_ms, " ms"),
        fmt_opt_f64(r.breakdown.network_one_way_ms, " ms"),
        r.breakdown.bottleneck_stage.as_deref().unwrap_or("-"),
        direct_vs_relay,
    );
    let _ = writeln!(
        out,
        "| Stage | Avg (ms) | Max (ms) | Share | Detail |\n|---|---:|---:|---:|---|"
    );
    for s in &r.breakdown.stages {
        let _ = writeln!(
            out,
            "| {} (`{}`) | {} | {} | {:.1}% | {} |",
            s.label,
            s.id,
            fmt_opt_f64(s.avg_ms, ""),
            fmt_opt_f64(s.max_ms, ""),
            s.share_pct,
            s.detail
        );
    }
    out.push('\n');

    // QUIC transport legs
    let _ = writeln!(out, "## 4. QUIC Transport Links (Full Hop Stats & IPs)");
    let _ = writeln!(
        out,
        "| Leg | Local Addr | Remote Addr | RTT avg/min (ms) | Loss % (lost/sent) | CWND | MTU | Cong Events | Blocked (data/stream/uni) | Blackholes |\n|---|---|---|---:|---:|---:|---:|---:|---:|---:|"
    );
    push_quic_row(&mut out, "Center↔Host (sig)", &r.center_signaling.host_quic);
    push_quic_row(&mut out, "Center↔Ctrl (sig)", &r.center_signaling.controller_quic);
    if let Some(ref rel) = r.relay
        && rel.is_edge
    {
        if let Some(ref q) = rel.host_quic {
            push_quic_row(&mut out, "Relay↔Host", q);
        }
        if let Some(ref q) = rel.ctrl_quic {
            push_quic_row(&mut out, "Relay↔Ctrl", q);
        }
    }
    if let Some(ref h) = r.host {
        if let Some(ref q) = h.relay_quic {
            push_quic_row(&mut out, "Host→Relay", q);
        }
        if let Some(ref q) = h.direct.direct_quic {
            push_quic_row(&mut out, "Host↔Ctrl (direct)", q);
        }
        if let Some(ref q) = h.direct.alt_direct_quic {
            push_quic_row(&mut out, "Host↔Ctrl (direct alt)", q);
        }
    }
    if let Some(ref c) = r.controller {
        if let Some(ref q) = c.relay_quic {
            push_quic_row(&mut out, "Ctrl→Relay", q);
        }
        if let Some(ref q) = c.direct_quic {
            push_quic_row(&mut out, "Ctrl↔Host (direct)", q);
        }
        if let Some(ref q) = c.alt_direct_quic {
            push_quic_row(&mut out, "Ctrl↔Host (direct alt)", q);
        }
    }
    if r.relay.as_ref().is_some_and(|rel| !rel.is_edge) {
        let _ = writeln!(
            out,
            "- Note: Center acts as relay; Relay↔Host and Relay↔Ctrl share the Center signaling QUIC connections above."
        );
    }
    out.push('\n');

    // Direct P2P details
    let _ = writeln!(out, "## 5. Direct P2P & NAT Traversal State");
    if let Some(ref h) = r.host {
        let extra = if h.direct.active_direct_kind.is_some()
            || h.direct.alt_direct_peer_addr.is_some()
            || h.direct.selector_alt_direct_rtt_ms.is_some()
            || h.direct.selector_relay_score_ms.is_some()
            || h.direct.selector_direct_score_ms.is_some()
            || h.direct.selector_alt_direct_score_ms.is_some()
        {
            format!(
                ", activeKind=`{:?}`, altDirect=`{:?}` (`{:?}`), selectorAltDirectRTT=`{}`, scores(relay/direct/alt)=`{}/{}/{}`",
                h.direct.active_direct_kind,
                h.direct.alt_direct_peer_addr,
                h.direct.alt_direct_kind,
                fmt_opt_f64(h.direct.selector_alt_direct_rtt_ms, " ms"),
                fmt_opt_f64(h.direct.selector_relay_score_ms, " ms"),
                fmt_opt_f64(h.direct.selector_direct_score_ms, " ms"),
                fmt_opt_f64(h.direct.selector_alt_direct_score_ms, " ms"),
            )
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "- Host Direct: enabled=`{}`, state=`{}`, round=`{}`, failures=`{}`, mediaPath=`{}`, natType=`{:?}`, portMapped=`{:?}`, directMethod=`{:?}`, prflx=`{}`, selectorRelayRTT=`{}`, selectorDirectRTT=`{}`, directPeer=`{:?}`{}",
            h.direct.enabled,
            h.direct.state,
            h.direct.round,
            h.direct.failures,
            h.direct.media_path,
            h.direct.nat_type,
            h.direct.port_mapped_addr,
            h.direct.direct_method,
            h.direct.prflx_discovered,
            fmt_opt_f64(h.direct.selector_relay_rtt_ms, " ms"),
            fmt_opt_f64(h.direct.selector_direct_rtt_ms, " ms"),
            h.direct.direct_peer_addr,
            extra,
        );
        let _ = writeln!(
            out,
            "  - Host observed=`{:?}` | localCandidates=`{:?}` | peerCandidates=`{:?}`",
            h.direct.observed_addr, h.direct.local_candidates, h.direct.peer_candidates
        );
    } else {
        let _ = writeln!(out, "- Host direct state unavailable: {:?}", r.host_error);
    }
    if let Some(ref c) = r.controller {
        let alt_extra = if c.active_direct_kind.is_some() || c.alt_direct_peer_addr.is_some() {
            format!(
                ", activeKind=`{:?}`, altDirect=`{:?}` (`{:?}`)",
                c.active_direct_kind, c.alt_direct_peer_addr, c.alt_direct_kind
            )
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "- Controller Direct: connected=`{}`, mediaPath=`{}`, natType=`{:?}`, portMapped=`{:?}`, directMethod=`{:?}`, prflx=`{}`, directPeer=`{:?}`{}, observed=`{:?}`, localCandidates=`{:?}`, peerCandidates=`{:?}`",
            c.direct_connected,
            c.media_path,
            c.nat_type,
            c.port_mapped_addr,
            c.direct_method,
            c.prflx_discovered,
            c.direct_peer_addr,
            alt_extra,
            c.observed_addr,
            c.local_candidates,
            c.peer_candidates
        );
    }
    out.push('\n');

    // Host pipeline
    let _ = writeln!(out, "## 6. Host Capture / Encode / Flow Control");
    if let Some(ref h) = r.host {
        let _ = writeln!(
            out,
            "- Host Info: hostname=`{}`, os=`{}`, version=`{}`, platform=`{}`, kind=`{}`, uptime=`{}s`, audioEnabled=`{}`, micActive=`{}`, awdlActive=`{:?}`",
            h.hostname,
            h.os,
            h.version,
            h.platform,
            h.session_kind,
            h.uptime_secs,
            h.audio_enabled,
            h.mic_active,
            h.awdl_active
        );
        if !h.streams.is_empty() {
            let _ = writeln!(
                out,
                "| Stream | Display | Codec / Encoder (HW?) | Res @ FPS | Bitrate (tgt/app/cap kbps) | SRTT/Min/QDelay (ms) | CapWait | Encode (avg/max) | FlowWait (avg/max) | SendQ | Inflight/Win | Stalls/LossEst | FrameBytes |\n|---:|---:|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|"
            );
            for s in &h.streams {
                let _ = writeln!(
                    out,
                    "| {} | {} | {} / {} ({:?}) | {}x{} @ {:.1}/{} | {}/{}/{} | {:.1}/{:.1}/{} | {} | {}/{} | {}/{} | {} | {}/{} KB (f={}, streams={}) | {}/{} ({}) | {}/{} B |",
                    s.stream,
                    s.display,
                    s.codec.as_deref().unwrap_or("-"),
                    s.encoder_name.as_deref().unwrap_or("-"),
                    s.hardware,
                    s.width,
                    s.height,
                    s.encoded_fps,
                    s.target_fps,
                    s.target_bitrate_kbps,
                    s.applied_bitrate_kbps,
                    fmt_opt_f64(s.estimated_capacity_kbps, ""),
                    s.srtt_ms,
                    s.min_rtt_ms,
                    fmt_opt_f64(s.queue_delay_ms, ""),
                    fmt_opt_f64(s.capture_wait_ms, "ms"),
                    fmt_opt_f64(s.encode_ms, "ms"),
                    fmt_opt_f64(s.encode_max_ms, "ms"),
                    fmt_opt_f64(s.flow_wait_ms, "ms"),
                    fmt_opt_f64(s.flow_wait_max_ms, "ms"),
                    fmt_opt_f64(s.send_queue_ms, "ms"),
                    s.inflight_bytes / 1024,
                    s.window_bytes / 1024,
                    s.inflight_frames,
                    s.active_frame_streams,
                    s.last_report_stalled,
                    s.last_report_frames,
                    fmt_opt_f64(s.loss_estimate_pct, "%"),
                    s.last_frame_bytes,
                    s.avg_frame_bytes,
                );
            }
        }
    } else {
        let _ = writeln!(out, "- Host pipeline stats unavailable: {:?}", r.host_error);
    }
    out.push('\n');

    // Controller pipeline
    let _ = writeln!(out, "## 7. Controller Reorder / Decode / Render / A-V Sync");
    if let Some(ref c) = r.controller {
        let _ = writeln!(
            out,
            "- Controller Info: name=`{}`, os=`{}`, version=`{}`, uptime=`{}s`, res=`{}x{}`, fps=`{:.1}`, kbps=`{:.1}`, appRtt=`{}` (min `{}`, jitter `{}`), recentStallPct=`{:.2}%`, skipped/total=`{}/{}`",
            c.name,
            c.os,
            c.version,
            c.uptime_secs,
            c.width,
            c.height,
            c.fps,
            c.kbps,
            fmt_opt_f64(c.app_rtt_ms, "ms"),
            fmt_opt_f64(c.app_min_rtt_ms, "ms"),
            fmt_opt_f64(c.app_jitter_ms, "ms"),
            c.stall_pct,
            c.skipped_frames,
            c.total_frames
        );
        if !c.streams.is_empty() {
            let _ = writeln!(
                out,
                "| Stream | Held (frames/bytes) | ReorderWait avg/max (ms) | LostReports | KeyframeReqs | Skipped | Stalled (cumul) | Delivered |\n|---:|---:|---:|---:|---:|---:|---:|---:|"
            );
            for s in &c.streams {
                let _ = writeln!(
                    out,
                    "| {} | {}/{} B | {:.1} / {:.1} | {} | {} | {} | {} | {} |",
                    s.stream,
                    s.held_frames,
                    s.held_bytes,
                    s.reorder_wait_avg_ms,
                    s.reorder_wait_max_ms,
                    s.lost_reports,
                    s.keyframe_requests,
                    s.skipped_frames,
                    s.stalled_frames,
                    s.delivered_frames
                );
            }
        }
        if let Some(ref fe) = c.frontend {
            let _ = writeln!(
                out,
                "- Frontend WebCodecs/Render ({:?}): decode=`{}/{}` (queue `{:?}`), render=`{}`, enhance=`{:?}`, wsRtt=`{}`, avSync=`{:?}` (videoDelay `{}`, extraAudio `{}`, skew `{}`), audio=`{:?}` (buf `{}` / tgt `{}`, underruns `{:?}`, skips `{:?}`), telemetryAge=`{:?}ms`",
                fe.frontend_kind,
                fmt_opt_f64(fe.decode_ms, "ms"),
                fmt_opt_f64(fe.decode_max_ms, "ms"),
                fe.decode_queue_size,
                fmt_opt_f64(fe.render_ms, "ms"),
                fe.enhance_level,
                fmt_opt_f64(fe.ws_rtt_ms, "ms"),
                fe.av_sync_enabled,
                fmt_opt_f64(fe.av_sync_video_delay_ms, "ms"),
                fmt_opt_f64(fe.av_sync_extra_audio_ms, "ms"),
                fmt_opt_f64(fe.av_sync_skew_ms, "ms"),
                fe.audio_enabled,
                fmt_opt_f64(fe.audio_buffered_ms, "ms"),
                fmt_opt_f64(fe.audio_target_ms, "ms"),
                fe.audio_underruns,
                fe.audio_skips,
                fe.reported_age_ms
            );
        }
    } else {
        let _ = writeln!(out, "- Controller stats unavailable: {:?}", r.controller_error);
    }
    out.push('\n');

    // Relay Latency Matrix
    let _ = writeln!(out, "## 8. Relay Node Probed Latency Matrix");
    if r.latency_matrix.is_empty() {
        let _ = writeln!(out, "- No relay node latency probes recorded.");
    } else {
        let _ = writeln!(
            out,
            "| Selected | Node ID | Name | Region | Public Addr | Host RTT | Ctrl RTT | Combined RTT | Host probe loss | Ctrl probe loss | Cost (ms) |\n|---|---|---|---|---|---:|---:|---:|---:|---:|---:|"
        );
        for n in &r.latency_matrix {
            let _ = writeln!(
                out,
                "| {} | `{}` | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
                if n.selected { "YES" } else { "" },
                n.node_id,
                if n.node_name.is_empty() { "-" } else { &n.node_name },
                if n.region.is_empty() { "-" } else { &n.region },
                if n.public_addr.is_empty() { "-" } else { &n.public_addr },
                n.host_rtt_ms.map(|v| format!("{v}ms")).unwrap_or_else(|| "-".into()),
                n.ctrl_rtt_ms.map(|v| format!("{v}ms")).unwrap_or_else(|| "-".into()),
                n.combined_rtt_ms.map(|v| format!("{v}ms")).unwrap_or_else(|| "-".into()),
                n.host_loss_pct.map(|v| format!("{v}%")).unwrap_or_else(|| "-".into()),
                n.ctrl_loss_pct.map(|v| format!("{v}%")).unwrap_or_else(|| "-".into()),
                n.combined_cost_ms.map(|v| v.to_string()).unwrap_or_else(|| "-".into()),
            );
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_proto::debug::{
        ControllerFrontendDebug, ControllerStreamDebug, HostDirectDebug, HostStreamDebug,
    };

    #[test]
    fn breakdown_and_findings_surface_bottlenecks_and_ips() {
        let meta = SessionDebugMeta {
            session_id: "000000000000002a".into(),
            host_code: 123_456,
            host_name: "win-box".into(),
            host_os: "Windows".into(),
            host_ip: "203.0.113.10".into(),
            host_device_id: None,
            host_user_id: None,
            controller_name: "macbook".into(),
            controller_username: Some("alice".into()),
            controller_user_id: Some("u1".into()),
            controller_ip: "198.51.100.22".into(),
            same_account: false,
            guest_throttled: false,
            throttle_kbps: None,
            file_limit_bytes: None,
            path_mode: "relayed".into(),
            routed_to_edge: true,
            center_activated: false,
            relay_node_id: Some("edge-tok".into()),
            relay_node_name: "Tokyo".into(),
            started_at: 1_700_000_000,
            duration_secs: 60,
            relay_bytes: 1_000_000,
            file_bytes: 0,
            current_bps: 400_000,
        };
        let host = HostSessionDebug {
            hostname: "win-box".into(),
            os: "Windows".into(),
            version: "0.4.2".into(),
            platform: "windows".into(),
            session_kind: "desktop".into(),
            uptime_secs: 60,
            socks5_proxy: false,
            relay_node_id: Some("edge-tok".into()),
            relay_quic: Some(QuicLinkStats {
                local_addr: Some("192.168.1.50:55000".into()),
                remote_addr: Some("198.18.0.1:4433".into()),
                rtt_ms: 88.0,
                min_rtt_ms: 30.0,
                sent_packets: 1000,
                lost_packets: 45,
                loss_pct: 4.5,
                ..Default::default()
            }),
            direct: HostDirectDebug {
                enabled: true,
                state: "retrying".into(),
                round: 2,
                failures: 2,
                observed_addr: Some("203.0.113.10:55000".into()),
                local_candidates: vec!["192.168.1.50:55000".into()],
                peer_candidates: vec!["198.51.100.22:60000".into()],
                media_path: "relay".into(),
                nat_type: Some("symmetric_rand".into()),
                ..Default::default()
            },
            streams: vec![HostStreamDebug {
                stream: 0,
                codec: Some("h264".into()),
                encoder_name: Some("x264".into()),
                hardware: Some(false),
                width: 1920,
                height: 1080,
                encode_ms: Some(18.5),
                encode_max_ms: Some(27.0),
                capture_wait_ms: Some(2.0),
                flow_wait_ms: Some(12.0),
                send_queue_ms: Some(1.0),
                srtt_ms: 90.0,
                ..Default::default()
            }],
            ..Default::default()
        };
        let ctrl = ControllerSessionDebug {
            name: "macbook".into(),
            os: "macOS".into(),
            version: "0.4.2".into(),
            media_path: "relay".into(),
            observed_addr: Some("198.51.100.22:60000".into()),
            local_candidates: vec!["10.0.0.12:60000".into()],
            nat_type: Some("symmetric_seq".into()),
            app_rtt_ms: Some(120.0),
            app_min_rtt_ms: Some(65.0),
            stall_pct: 4.0,
            streams: vec![ControllerStreamDebug {
                stream: 0,
                reorder_wait_avg_ms: 14.0,
                reorder_wait_max_ms: 30.0,
                ..Default::default()
            }],
            frontend: Some(ControllerFrontendDebug {
                frontend_kind: Some("web".into()),
                decode_ms: Some(4.5),
                render_ms: Some(1.5),
                av_sync_enabled: Some(true),
                av_sync_video_delay_ms: Some(35.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let endpoints = EndpointSummary {
            host_public_ip: "203.0.113.10".into(),
            host_signaling_remote: "203.0.113.10:55000".into(),
            host_signaling_local: Some("198.18.0.1".into()),
            host_observed_addr: host.direct.observed_addr.clone(),
            host_nat_type: Some("symmetric_rand".into()),
            host_port_mapped_addr: None,
            host_direct_method: None,
            host_local_candidates: host.direct.local_candidates.clone(),
            host_direct_peer_addr: None,
            host_socks5_proxy: Some(false),
            controller_public_ip: "198.51.100.22".into(),
            controller_signaling_remote: "198.51.100.22:60000".into(),
            controller_signaling_local: Some("198.18.0.1".into()),
            controller_observed_addr: ctrl.observed_addr.clone(),
            controller_nat_type: Some("symmetric_seq".into()),
            controller_port_mapped_addr: None,
            controller_direct_method: None,
            controller_local_candidates: ctrl.local_candidates.clone(),
            controller_direct_peer_addr: None,
            controller_socks5_proxy: Some(false),
            relay_node_id: Some("edge-tok".into()),
            relay_node_name: "Tokyo".into(),
            relay_region: "ap-northeast".into(),
            relay_public_addr: Some("198.18.0.1:4433".into()),
            relay_host_addr: Some("203.0.113.10:55000".into()),
            relay_ctrl_addr: Some("198.51.100.22:60000".into()),
            candidate_node_ids: vec!["edge-tok".into(), "edge-sin".into()],
            effective_media_path: "relayed".into(),
        };
        let center = CenterSignalingDebug {
            host_quic: QuicLinkStats::default(),
            controller_quic: QuicLinkStats::default(),
            host_open_frame_streams: 1,
            ctrl_open_frame_streams: 0,
            host_open_file_streams: 0,
            ctrl_open_file_streams: 0,
            last_video_ago_ms: Some(12),
        };
        let matrix = vec![
            RelayNodeMatrixEntry {
                node_id: "edge-tok".into(),
                node_name: "Tokyo".into(),
                region: "ap-northeast".into(),
                public_addr: "198.18.0.1:4433".into(),
                host_rtt_ms: Some(50),
                ctrl_rtt_ms: Some(70),
                combined_rtt_ms: Some(120),
                host_loss_pct: None,
                ctrl_loss_pct: None,
                combined_cost_ms: Some(120),
                selected: true,
            },
            RelayNodeMatrixEntry {
                node_id: "edge-sin".into(),
                node_name: "Singapore".into(),
                region: "ap-southeast".into(),
                public_addr: "198.18.0.2:4433".into(),
                host_rtt_ms: Some(20),
                ctrl_rtt_ms: Some(30),
                combined_rtt_ms: Some(50),
                host_loss_pct: None,
                ctrl_loss_pct: None,
                combined_cost_ms: Some(50),
                selected: false,
            },
        ];
        let breakdown = compute_breakdown("relayed", Some(&host), Some(&ctrl), None);
        assert!(breakdown.estimated_total_ms.unwrap() > 140.0);
        assert_eq!(
            breakdown.bottleneck_stage.as_deref(),
            Some("Network Propagation (~1/2 RTT)")
        );

        let findings = analyze_findings(
            &meta,
            &endpoints,
            &center,
            None,
            None,
            Some(&host),
            None,
            Some(&ctrl),
            None,
            &matrix,
            &breakdown,
        );
        let codes: Vec<_> = findings.iter().map(|f| f.code.as_str()).collect();
        assert!(codes.contains(&"DUAL_SYMMETRIC_NAT"));
        assert!(codes.contains(&"MEDIA_RELAYED"));
        assert!(codes.contains(&"QUIC_PACKET_LOSS"));
        assert!(codes.contains(&"SLOW_SOFTWARE_ENCODE"));
        assert!(codes.contains(&"SUBOPTIMAL_RELAY"));
        assert!(codes.contains(&"AV_SYNC_DELAY"));

        let resp = SessionDebugResponse {
            collected_at: 1_700_000_060,
            collected_at_iso: format_utc_iso(1_700_000_060),
            collection_ms: 14,
            session: meta,
            endpoints,
            center_signaling: center,
            relay: None,
            relay_error: None,
            host: Some(host),
            host_error: None,
            host_probe_ms: Some(8),
            controller: Some(ctrl),
            controller_error: None,
            controller_probe_ms: Some(12),
            latency_matrix: matrix,
            breakdown,
            findings,
            ai_report: String::new(),
        };
        let md = build_ai_report(&resp);
        assert!(md.contains("203.0.113.10"));
        assert!(md.contains("198.51.100.22"));
        assert!(md.contains("198.18.0.1:4433"));
        assert!(md.contains("symmetric_rand"));
        assert!(md.contains("QUIC_PACKET_LOSS"));
        assert!(md.contains("edge-sin"));
    }

    #[test]
    fn non_edge_center_deduplicates_relay_legs_and_populates_center_matrix() {
        let meta = SessionDebugMeta {
            session_id: "b30d6c4da3ca96f7".into(),
            host_code: 787_833,
            host_name: "host-a".into(),
            host_os: "Windows".into(),
            host_ip: "71.47.132.134".into(),
            host_device_id: None,
            host_user_id: None,
            controller_name: "ctrl-b".into(),
            controller_username: Some("danran".into()),
            controller_user_id: None,
            controller_ip: "72.18.82.150".into(),
            same_account: true,
            guest_throttled: false,
            throttle_kbps: None,
            file_limit_bytes: None,
            path_mode: "direct".into(),
            routed_to_edge: false,
            center_activated: false,
            relay_node_id: Some(CENTER_NODE_ID.into()),
            relay_node_name: "Center".into(),
            started_at: 1_700_000_000,
            duration_secs: 44,
            relay_bytes: 1000,
            file_bytes: 0,
            current_bps: 500,
        };
        let host_q = QuicLinkStats {
            rtt_ms: 254.4,
            min_rtt_ms: 244.1,
            sent_packets: 100,
            ..Default::default()
        };
        let ctrl_q = QuicLinkStats {
            rtt_ms: 525.8,
            min_rtt_ms: 307.0,
            sent_packets: 100,
            ..Default::default()
        };
        let center = CenterSignalingDebug {
            host_quic: host_q.clone(),
            controller_quic: ctrl_q.clone(),
            host_open_frame_streams: 0,
            ctrl_open_frame_streams: 0,
            host_open_file_streams: 0,
            ctrl_open_file_streams: 0,
            last_video_ago_ms: None,
        };
        let relay = RelaySessionDebug {
            node_id: CENTER_NODE_ID.into(),
            node_name: "Center".into(),
            region: "center".into(),
            is_edge: false,
            host_quic: Some(host_q),
            ctrl_quic: Some(ctrl_q),
            ..Default::default()
        };
        let mut endpoints = EndpointSummary {
            host_public_ip: meta.host_ip.clone(),
            host_signaling_remote: "71.47.132.134:57709".into(),
            host_signaling_local: Some("172.20.0.2".into()),
            host_observed_addr: None,
            host_nat_type: None,
            host_port_mapped_addr: None,
            host_direct_method: None,
            host_local_candidates: vec![],
            host_direct_peer_addr: None,
            host_socks5_proxy: Some(false),
            controller_public_ip: meta.controller_ip.clone(),
            controller_signaling_remote: "72.18.82.150:65151".into(),
            controller_signaling_local: Some("172.20.0.2".into()),
            controller_observed_addr: None,
            controller_nat_type: None,
            controller_port_mapped_addr: None,
            controller_direct_method: None,
            controller_local_candidates: vec![],
            controller_direct_peer_addr: None,
            controller_socks5_proxy: Some(false),
            relay_node_id: Some(CENTER_NODE_ID.into()),
            relay_node_name: "Center".into(),
            relay_region: "center".into(),
            relay_public_addr: None,
            relay_host_addr: None,
            relay_ctrl_addr: None,
            candidate_node_ids: vec![],
            effective_media_path: "relayed".into(),
        };
        let matrix = build_latency_matrix(
            &[],
            &[],
            Some(CENTER_NODE_ID),
            &[],
            &[],
            Some(254),
            Some(526),
        );
        assert_eq!(matrix.len(), 1);
        assert_eq!(matrix[0].host_rtt_ms, Some(254));
        assert_eq!(matrix[0].ctrl_rtt_ms, Some(526));
        assert_eq!(matrix[0].combined_rtt_ms, Some(780));

        let breakdown = compute_breakdown("relayed", None, None, Some(&relay));
        let findings = analyze_findings(
            &meta,
            &endpoints,
            &center,
            Some(&relay),
            None,
            None,
            None,
            None,
            None,
            &matrix,
            &breakdown,
        );
        assert_eq!(
            findings.iter().filter(|f| f.code == "QUIC_BUFFERBLOAT").count(),
            1,
            "Center↔Ctrl bloat must not be duplicated into Relay↔Ctrl when is_edge=false"
        );

        endpoints.effective_media_path = "direct".into();
        let resp = SessionDebugResponse {
            collected_at: 1_700_000_044,
            collected_at_iso: format_utc_iso(1_700_000_044),
            collection_ms: 10,
            session: meta,
            endpoints,
            center_signaling: center,
            relay: Some(relay),
            relay_error: None,
            host: None,
            host_error: None,
            host_probe_ms: None,
            controller: None,
            controller_error: None,
            controller_probe_ms: None,
            latency_matrix: matrix,
            breakdown,
            findings,
            ai_report: String::new(),
        };
        let md = build_ai_report(&resp);
        assert!(!md.contains("| Relay↔Host |"));
        assert!(!md.contains("| Relay↔Ctrl |"));
        assert!(md.contains("Center acts as relay"));
        assert!(md.contains("| 254ms | 526ms | 780ms |"));
    }

    #[test]
    fn tun_proxy_finding_detects_fake_ip_and_explicit_bypass_state() {
        let meta = SessionDebugMeta {
            session_id: "1234".into(),
            host_code: 111_222,
            host_name: "h".into(),
            host_os: "Windows".into(),
            host_ip: "1.1.1.1".into(),
            host_device_id: None,
            host_user_id: None,
            controller_name: "c".into(),
            controller_username: None,
            controller_user_id: None,
            controller_ip: "2.2.2.2".into(),
            same_account: true,
            guest_throttled: false,
            throttle_kbps: None,
            file_limit_bytes: None,
            path_mode: "direct".into(),
            routed_to_edge: false,
            center_activated: false,
            relay_node_id: Some(CENTER_NODE_ID.into()),
            relay_node_name: "Center".into(),
            started_at: 1_700_000_000,
            duration_secs: 10,
            relay_bytes: 0,
            file_bytes: 0,
            current_bps: 0,
        };
        let endpoints = EndpointSummary {
            host_public_ip: "1.1.1.1".into(),
            host_signaling_remote: "1.1.1.1:5000".into(),
            host_signaling_local: None,
            host_observed_addr: None,
            host_nat_type: None,
            host_port_mapped_addr: None,
            host_direct_method: None,
            host_local_candidates: vec![],
            host_direct_peer_addr: None,
            host_socks5_proxy: Some(false),
            controller_public_ip: "2.2.2.2".into(),
            controller_signaling_remote: "2.2.2.2:6000".into(),
            controller_signaling_local: None,
            controller_observed_addr: None,
            controller_nat_type: None,
            controller_port_mapped_addr: None,
            controller_direct_method: None,
            controller_local_candidates: vec![],
            controller_direct_peer_addr: None,
            controller_socks5_proxy: Some(false),
            relay_node_id: Some(CENTER_NODE_ID.into()),
            relay_node_name: "Center".into(),
            relay_region: "center".into(),
            relay_public_addr: None,
            relay_host_addr: None,
            relay_ctrl_addr: None,
            candidate_node_ids: vec![],
            effective_media_path: "direct".into(),
        };
        let center = CenterSignalingDebug {
            host_quic: QuicLinkStats::default(),
            controller_quic: QuicLinkStats::default(),
            host_open_frame_streams: 0,
            ctrl_open_frame_streams: 0,
            host_open_file_streams: 0,
            ctrl_open_file_streams: 0,
            last_video_ago_ms: None,
        };
        let bd = compute_breakdown("direct", None, None, None);

        // 1. Legacy client without explicit tun_detected: inferred via Fake-IP + severe inflation => critical
        let legacy_ctrl = ControllerSessionDebug {
            local_candidates: vec!["198.18.0.1:59687".into(), "72.18.82.150:65151".into()],
            relay_quic: Some(QuicLinkStats {
                remote_addr: Some("198.18.1.21:4433".into()),
                rtt_ms: 705.7,
                min_rtt_ms: 307.1,
                ..Default::default()
            }),
            ..Default::default()
        };
        let f1 = analyze_findings(
            &meta,
            &endpoints,
            &center,
            None,
            None,
            None,
            None,
            Some(&legacy_ctrl),
            None,
            &[],
            &bd,
        );
        let t1 = f1.iter().find(|f| f.code == "TUN_PROXY_DETECTED").unwrap();
        assert_eq!(t1.severity, "critical");

        // 2. Explicit TUN active on system path with mild bloat => warning
        let sys_ctrl = ControllerSessionDebug {
            tun_detected: Some(true),
            tun_iface: Some("Meta".into()),
            physical_uplink: Some("Ethernet (if=12)".into()),
            tun_bypass_status: Some("disabled".into()),
            signaling_path_kind: Some("system".into()),
            active_direct_kind: Some("system".into()),
            direct_quic: Some(QuicLinkStats {
                rtt_ms: 90.0,
                min_rtt_ms: 70.0,
                ..Default::default()
            }),
            ..Default::default()
        };
        let f2 = analyze_findings(
            &meta,
            &endpoints,
            &center,
            None,
            None,
            None,
            None,
            Some(&sys_ctrl),
            None,
            &[],
            &bd,
        );
        let t2 = f2.iter().find(|f| f.code == "TUN_PROXY_DETECTED").unwrap();
        assert_eq!(t2.severity, "warning");

        // 3. Bypassed via physical_bypass => info
        let bypassed_ctrl = ControllerSessionDebug {
            tun_detected: Some(true),
            tun_iface: Some("utun4".into()),
            physical_uplink: Some("en0 (if=6)".into()),
            tun_bypass_status: Some("ready".into()),
            signaling_path_kind: Some("physical_bypass".into()),
            active_direct_kind: Some("physical_bypass".into()),
            ..Default::default()
        };
        let f3 = analyze_findings(
            &meta,
            &endpoints,
            &center,
            None,
            None,
            None,
            None,
            Some(&bypassed_ctrl),
            None,
            &[],
            &bd,
        );
        let t3 = f3.iter().find(|f| f.code == "TUN_PROXY_DETECTED").unwrap();
        assert_eq!(t3.severity, "info");
    }

    #[test]
    fn breakdown_and_report_format_direct_vs_relay_and_alt_direct_unambiguously() {
        let host = HostSessionDebug {
            hostname: "win-h".into(),
            os: "Windows".into(),
            version: "0.4.8-rc.1".into(),
            platform: "windows".into(),
            session_kind: "desktop".into(),
            tun_detected: Some(true),
            tun_bypass_status: Some("ready".into()),
            signaling_path_kind: Some("physical_bypass".into()),
            direct: HostDirectDebug {
                enabled: true,
                state: "established".into(),
                media_path: "direct".into(),
                active_direct_kind: Some("physical_bypass".into()),
                alt_direct_peer_addr: Some("72.18.82.150:60000".into()),
                alt_direct_kind: Some("system".into()),
                direct_quic: Some(QuicLinkStats {
                    rtt_ms: 538.0,
                    min_rtt_ms: 251.0,
                    ..Default::default()
                }),
                alt_direct_quic: Some(QuicLinkStats {
                    local_addr: Some("[::]:57709".into()),
                    remote_addr: Some("72.18.82.150:60000".into()),
                    rtt_ms: 700.0,
                    min_rtt_ms: 260.0,
                    ..Default::default()
                }),
                selector_relay_rtt_ms: Some(295.8),
                selector_direct_rtt_ms: Some(251.0),
                selector_alt_direct_rtt_ms: Some(260.0),
                selector_relay_score_ms: Some(310.0),
                selector_direct_score_ms: Some(236.0),
                selector_alt_direct_score_ms: Some(720.0),
                ..Default::default()
            },
            streams: vec![HostStreamDebug {
                stream: 0,
                queue_delay_ms: Some(340.3),
                ..Default::default()
            }],
            ..Default::default()
        };
        let ctrl = ControllerSessionDebug {
            name: "ctrl-c".into(),
            os: "Windows".into(),
            version: "0.4.8-rc.1".into(),
            media_path: "direct".into(),
            alt_direct_peer_addr: Some("71.47.132.134:57709".into()),
            alt_direct_kind: Some("system".into()),
            alt_direct_quic: Some(QuicLinkStats {
                local_addr: Some("[::]:59687".into()),
                remote_addr: Some("71.47.132.134:57709".into()),
                rtt_ms: 710.0,
                min_rtt_ms: 255.0,
                ..Default::default()
            }),
            streams: vec![ControllerStreamDebug {
                stream: 0,
                stalled_frames: 8,
                delivered_frames: 180,
                ..Default::default()
            }],
            ..Default::default()
        };

        // Direct slower than Relay case (e.g. direct 538.0 vs relay 295.8)
        let bd_slower = compute_breakdown("direct", Some(&host), Some(&ctrl), None);
        let net_stage = bd_slower
            .stages
            .iter()
            .find(|s| s.id == "network_one_way")
            .unwrap();
        assert!(net_stage.detail.contains("~125.5 ms base + ~143.5 ms queuing"));
        assert!(net_stage.detail.contains("asymmetric send-side queuing=340.3 ms"));

        let meta = SessionDebugMeta {
            session_id: "s1".into(),
            host_code: 1,
            host_name: "win-h".into(),
            host_os: "Windows".into(),
            host_ip: "71.47.132.134".into(),
            host_device_id: None,
            host_user_id: None,
            controller_name: "ctrl-c".into(),
            controller_username: None,
            controller_user_id: None,
            controller_ip: "72.18.82.150".into(),
            same_account: true,
            guest_throttled: false,
            throttle_kbps: None,
            file_limit_bytes: None,
            path_mode: "direct".into(),
            routed_to_edge: false,
            center_activated: false,
            relay_node_id: Some(CENTER_NODE_ID.into()),
            relay_node_name: "Center".into(),
            started_at: 1_700_000_000,
            duration_secs: 44,
            relay_bytes: 0,
            file_bytes: 0,
            current_bps: 0,
        };
        let endpoints = EndpointSummary {
            host_public_ip: "71.47.132.134".into(),
            host_signaling_remote: "71.47.132.134:57709".into(),
            host_signaling_local: None,
            host_observed_addr: None,
            host_nat_type: None,
            host_port_mapped_addr: None,
            host_direct_method: None,
            host_local_candidates: vec![],
            host_direct_peer_addr: Some("72.18.82.150:65151".into()),
            host_socks5_proxy: Some(false),
            controller_public_ip: "72.18.82.150".into(),
            controller_signaling_remote: "72.18.82.150:65151".into(),
            controller_signaling_local: None,
            controller_observed_addr: None,
            controller_nat_type: None,
            controller_port_mapped_addr: None,
            controller_direct_method: None,
            controller_local_candidates: vec![],
            controller_direct_peer_addr: Some("71.47.132.134:57709".into()),
            controller_socks5_proxy: Some(false),
            relay_node_id: Some(CENTER_NODE_ID.into()),
            relay_node_name: "Center".into(),
            relay_region: "center".into(),
            relay_public_addr: None,
            relay_host_addr: None,
            relay_ctrl_addr: None,
            candidate_node_ids: vec![],
            effective_media_path: "direct".into(),
        };
        let resp = SessionDebugResponse {
            collected_at: 1_700_000_044,
            collected_at_iso: format_utc_iso(1_700_000_044),
            collection_ms: 5,
            session: meta,
            endpoints,
            center_signaling: CenterSignalingDebug {
                host_quic: QuicLinkStats::default(),
                controller_quic: QuicLinkStats::default(),
                host_open_frame_streams: 0,
                ctrl_open_frame_streams: 0,
                host_open_file_streams: 0,
                ctrl_open_file_streams: 0,
                last_video_ago_ms: None,
            },
            relay: None,
            relay_error: None,
            host: Some(host.clone()),
            host_error: None,
            host_probe_ms: None,
            controller: Some(ctrl.clone()),
            controller_error: None,
            controller_probe_ms: None,
            latency_matrix: vec![],
            breakdown: bd_slower,
            findings: vec![],
            ai_report: String::new(),
        };
        let md_slower = build_ai_report(&resp);
        assert!(md_slower.contains("Direct +242.2 ms slower than Relay"));
        assert!(md_slower.contains("Host↔Ctrl (direct alt)"));
        assert!(md_slower.contains("Ctrl↔Host (direct alt)"));
        assert!(md_slower.contains("DIRECT ALT STANDBY QUIC"));
        assert!(md_slower.contains("recentStallPct="));
        assert!(md_slower.contains("Stalled (cumul)"));

        // Direct saves latency case
        let mut resp_faster = resp;
        resp_faster.breakdown.direct_vs_relay_diff_ms = Some(60.0);
        let md_faster = build_ai_report(&resp_faster);
        assert!(md_faster.contains("Direct saves 60.0 ms vs Relay"));
    }
}
