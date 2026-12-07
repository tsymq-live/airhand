use serde::{Deserialize, Serialize};

use crate::signal::NodeLatency;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct QuicLinkStats {
    pub local_addr: Option<String>,
    pub remote_addr: Option<String>,
    pub rtt_ms: f64,
    pub min_rtt_ms: f64,
    pub cwnd_bytes: u64,
    pub current_mtu: u16,
    pub sent_packets: u64,
    pub lost_packets: u64,
    pub lost_bytes: u64,
    pub loss_pct: f64,
    pub congestion_events: u64,
    pub black_holes_detected: u64,
    pub udp_tx_datagrams: u64,
    pub udp_tx_bytes: u64,
    pub udp_rx_datagrams: u64,
    pub udp_rx_bytes: u64,
    pub data_blocked: u64,
    pub stream_data_blocked: u64,
    pub streams_blocked_uni: u64,
    pub reset_streams: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct HostStreamDebug {
    pub stream: u8,
    pub display: u8,
    pub codec: Option<String>,
    pub encoder_name: Option<String>,
    pub hardware: Option<bool>,
    pub width: u32,
    pub height: u32,
    pub target_fps: u8,
    pub encoded_fps: f64,
    pub adaptive: bool,
    pub target_bitrate_kbps: u32,
    pub applied_bitrate_kbps: u32,
    pub estimated_capacity_kbps: Option<f64>,
    pub srtt_ms: f64,
    pub min_rtt_ms: f64,
    pub queue_delay_ms: Option<f64>,
    pub inflight_frames: u32,
    pub inflight_bytes: usize,
    pub window_bytes: usize,
    pub ack_stalled: bool,
    pub recovering: bool,
    pub active_frame_streams: usize,
    pub last_report_frames: u32,
    pub last_report_stalled: u32,
    pub loss_estimate_pct: Option<f64>,
    pub capture_wait_ms: Option<f64>,
    pub capture_wait_max_ms: Option<f64>,
    pub encode_ms: Option<f64>,
    pub encode_max_ms: Option<f64>,
    pub flow_wait_ms: Option<f64>,
    pub flow_wait_max_ms: Option<f64>,
    pub send_queue_ms: Option<f64>,
    pub last_frame_bytes: usize,
    pub avg_frame_bytes: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct HostDirectDebug {
    pub enabled: bool,
    pub state: String,
    pub round: u32,
    pub failures: u32,
    pub observed_addr: Option<String>,
    pub local_candidates: Vec<String>,
    pub peer_candidates: Vec<String>,
    pub media_path: String,
    pub selector_relay_rtt_ms: Option<f64>,
    pub selector_direct_rtt_ms: Option<f64>,
    pub direct_peer_addr: Option<String>,
    pub direct_quic: Option<QuicLinkStats>,
    pub nat_type: Option<String>,
    pub port_mapped_addr: Option<String>,
    pub direct_method: Option<String>,
    pub prflx_discovered: u32,
    pub active_direct_kind: Option<String>,
    pub alt_direct_peer_addr: Option<String>,
    pub alt_direct_kind: Option<String>,
    pub alt_direct_quic: Option<QuicLinkStats>,
    pub selector_alt_direct_rtt_ms: Option<f64>,
    pub selector_relay_score_ms: Option<f64>,
    pub selector_direct_score_ms: Option<f64>,
    pub selector_alt_direct_score_ms: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct HostSessionDebug {
    pub hostname: String,
    pub os: String,
    pub version: String,
    pub platform: String,
    pub session_kind: String,
    pub uptime_secs: u64,
    pub socks5_proxy: bool,
    pub relay_node_id: Option<String>,
    pub relay_quic: Option<QuicLinkStats>,
    pub direct: HostDirectDebug,
    pub audio_enabled: bool,
    pub mic_active: bool,
    pub awdl_active: Option<bool>,
    pub streams: Vec<HostStreamDebug>,
    pub node_latencies: Vec<NodeLatency>,
    pub tun_detected: Option<bool>,
    pub tun_iface: Option<String>,
    pub physical_uplink: Option<String>,
    pub tun_bypass_status: Option<String>,
    pub signaling_path_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codec_diagnostics: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ControllerStreamDebug {
    pub stream: u8,
    pub held_frames: usize,
    pub held_bytes: usize,
    pub reorder_wait_avg_ms: f64,
    pub reorder_wait_max_ms: f64,
    pub lost_reports: u64,
    pub keyframe_requests: u64,
    pub skipped_frames: u64,
    pub stalled_frames: u64,
    pub delivered_frames: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ControllerFrontendDebug {
    pub frontend_kind: Option<String>,
    pub decode_ms: Option<f64>,
    pub decode_max_ms: Option<f64>,
    pub decode_queue_size: Option<u32>,
    pub render_ms: Option<f64>,
    pub enhance_level: Option<String>,
    pub ws_rtt_ms: Option<f64>,
    pub av_sync_enabled: Option<bool>,
    pub av_sync_video_delay_ms: Option<f64>,
    pub av_sync_extra_audio_ms: Option<f64>,
    pub av_sync_skew_ms: Option<f64>,
    pub audio_enabled: Option<bool>,
    pub audio_buffered_ms: Option<f64>,
    pub audio_target_ms: Option<f64>,
    pub audio_underruns: Option<u64>,
    pub audio_skips: Option<u64>,
    pub reported_age_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decoder_codec: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hevc_status: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ControllerSessionDebug {
    pub name: String,
    pub os: String,
    pub version: String,
    pub uptime_secs: u64,
    pub socks5_proxy: bool,
    pub media_path: String,
    pub observed_addr: Option<String>,
    pub local_candidates: Vec<String>,
    pub peer_candidates: Vec<String>,
    pub relay_node_id: Option<String>,
    pub relay_quic: Option<QuicLinkStats>,
    pub direct_connected: bool,
    pub direct_peer_addr: Option<String>,
    pub direct_quic: Option<QuicLinkStats>,
    pub nat_type: Option<String>,
    pub port_mapped_addr: Option<String>,
    pub direct_method: Option<String>,
    pub prflx_discovered: u32,
    pub fps: f64,
    pub kbps: f64,
    pub app_rtt_ms: Option<f64>,
    pub app_min_rtt_ms: Option<f64>,
    pub app_jitter_ms: Option<f64>,
    pub stall_pct: f64,
    pub width: u16,
    pub height: u16,
    pub total_frames: u64,
    pub skipped_frames: u64,
    pub streams: Vec<ControllerStreamDebug>,
    pub frontend: Option<ControllerFrontendDebug>,
    pub node_latencies: Vec<NodeLatency>,
    pub tun_detected: Option<bool>,
    pub tun_iface: Option<String>,
    pub physical_uplink: Option<String>,
    pub tun_bypass_status: Option<String>,
    pub signaling_path_kind: Option<String>,
    pub active_direct_kind: Option<String>,
    pub alt_direct_peer_addr: Option<String>,
    pub alt_direct_kind: Option<String>,
    pub alt_direct_quic: Option<QuicLinkStats>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct RelaySessionDebug {
    pub node_id: String,
    pub node_name: String,
    pub region: String,
    pub public_addr: String,
    pub is_edge: bool,
    pub path_mode: String,
    pub duration_secs: u64,
    pub relay_bytes: u64,
    pub file_bytes: u64,
    pub current_bps: u64,
    pub host_addr: Option<String>,
    pub ctrl_addr: Option<String>,
    pub host_quic: Option<QuicLinkStats>,
    pub ctrl_quic: Option<QuicLinkStats>,
    pub host_open_frame_streams: u16,
    pub ctrl_open_frame_streams: u16,
    pub host_open_file_streams: u16,
    pub ctrl_open_file_streams: u16,
    pub guest_throttled: bool,
    pub throttle_kbps: Option<u64>,
    pub last_video_ago_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PeerDebugEnvelope {
    pub found: bool,
    pub host: Option<HostSessionDebug>,
    pub controller: Option<ControllerSessionDebug>,
    pub error: Option<String>,
}
