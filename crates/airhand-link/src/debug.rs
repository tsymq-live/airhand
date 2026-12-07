use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airhand_proto::debug::{
    ControllerStreamDebug, HostDirectDebug, HostStreamDebug, QuicLinkStats,
};

const MAX_TIMING_SAMPLES: usize = 120;
const TIMING_WINDOW: Duration = Duration::from_secs(5);
const FPS_WINDOW: Duration = Duration::from_secs(2);

pub fn canonical_addr(a: SocketAddr) -> String {
    SocketAddr::new(a.ip().to_canonical(), a.port()).to_string()
}

pub fn quic_stats(conn: &quinn::Connection, local_addr: Option<SocketAddr>) -> QuicLinkStats {
    let st = conn.stats();
    let loss_pct = if st.path.sent_packets > 0 {
        st.path.lost_packets as f64 * 100.0 / st.path.sent_packets as f64
    } else {
        0.0
    };
    QuicLinkStats {
        local_addr: local_addr.map(canonical_addr),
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

#[derive(Debug, Default)]
pub struct TimingMetric {
    avg: Option<f64>,
    samples: VecDeque<(Instant, f64)>,
}

impl TimingMetric {
    pub fn record(&mut self, ms: f64) {
        self.record_at(ms, Instant::now());
    }

    pub fn record_at(&mut self, ms: f64, now: Instant) {
        let ms = if ms.is_finite() && ms >= 0.0 { ms } else { 0.0 };
        self.avg = Some(match self.avg {
            Some(prev) => prev * 0.8 + ms * 0.2,
            None => ms,
        });
        while self
            .samples
            .front()
            .is_some_and(|(t, _)| now.saturating_duration_since(*t) > TIMING_WINDOW)
        {
            self.samples.pop_front();
        }
        if self.samples.len() >= MAX_TIMING_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back((now, ms));
    }

    pub fn snapshot(&mut self) -> (Option<f64>, Option<f64>) {
        self.snapshot_at(Instant::now())
    }

    pub fn snapshot_at(&mut self, now: Instant) -> (Option<f64>, Option<f64>) {
        while self
            .samples
            .front()
            .is_some_and(|(t, _)| now.saturating_duration_since(*t) > TIMING_WINDOW)
        {
            self.samples.pop_front();
        }
        let max = self
            .samples
            .iter()
            .map(|(_, v)| *v)
            .reduce(f64::max);
        (self.avg, max)
    }
}

#[derive(Debug, Default)]
struct HostStreamMetricsInner {
    display: u8,
    codec: Option<String>,
    encoder_name: Option<String>,
    hardware: Option<bool>,
    width: u32,
    height: u32,
    target_fps: u8,
    capture_wait: TimingMetric,
    encode: TimingMetric,
    flow_wait: TimingMetric,
    send_queue: TimingMetric,
    last_frame_bytes: usize,
    avg_frame_bytes: Option<f64>,
    frame_times: VecDeque<Instant>,
}

#[derive(Debug, Default)]
pub struct HostStreamMetrics {
    inner: Mutex<HostStreamMetricsInner>,
}

impl HostStreamMetrics {
    pub fn set_config(&self, display: u8, target_fps: u8) {
        let mut s = self.inner.lock().unwrap();
        s.display = display;
        s.target_fps = target_fps;
    }

    pub fn set_encoder(
        &self,
        codec: String,
        encoder_name: String,
        hardware: bool,
        width: u32,
        height: u32,
    ) {
        let mut s = self.inner.lock().unwrap();
        s.codec = Some(codec);
        s.encoder_name = Some(encoder_name);
        s.hardware = Some(hardware);
        s.width = width;
        s.height = height;
    }

    pub fn record_frame(
        &self,
        capture_wait_ms: Option<f64>,
        encode_ms: f64,
        flow_wait_ms: f64,
        send_queue_ms: f64,
        frame_bytes: usize,
    ) {
        let now = Instant::now();
        let mut s = self.inner.lock().unwrap();
        if let Some(cw) = capture_wait_ms {
            s.capture_wait.record_at(cw, now);
        }
        s.encode.record_at(encode_ms, now);
        s.flow_wait.record_at(flow_wait_ms, now);
        s.send_queue.record_at(send_queue_ms, now);
        s.last_frame_bytes = frame_bytes;
        s.avg_frame_bytes = Some(match s.avg_frame_bytes {
            Some(prev) => prev * 0.85 + frame_bytes as f64 * 0.15,
            None => frame_bytes as f64,
        });
        while s
            .frame_times
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) > FPS_WINDOW)
        {
            s.frame_times.pop_front();
        }
        s.frame_times.push_back(now);
    }

    pub fn to_stream_debug(
        &self,
        stream: u8,
        flow: &crate::flow::FlowSnapshot,
        active_frame_streams: usize,
    ) -> HostStreamDebug {
        let now = Instant::now();
        let mut s = self.inner.lock().unwrap();
        while s
            .frame_times
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) > FPS_WINDOW)
        {
            s.frame_times.pop_front();
        }
        let encoded_fps = if s.frame_times.len() >= 2 {
            let span = now
                .saturating_duration_since(*s.frame_times.front().unwrap())
                .as_secs_f64();
            if span > 0.05 {
                (s.frame_times.len() - 1) as f64 / span
            } else {
                0.0
            }
        } else {
            0.0
        };
        let (capture_wait_ms, capture_wait_max_ms) = s.capture_wait.snapshot_at(now);
        let (encode_ms, encode_max_ms) = s.encode.snapshot_at(now);
        let (flow_wait_ms, flow_wait_max_ms) = s.flow_wait.snapshot_at(now);
        let (send_queue_ms, _) = s.send_queue.snapshot_at(now);

        HostStreamDebug {
            stream,
            display: s.display,
            codec: s.codec.clone(),
            encoder_name: s.encoder_name.clone(),
            hardware: s.hardware,
            width: s.width,
            height: s.height,
            target_fps: s.target_fps,
            encoded_fps,
            adaptive: flow.adaptive,
            target_bitrate_kbps: flow.target_kbps,
            applied_bitrate_kbps: flow.applied_kbps,
            estimated_capacity_kbps: flow.estimated_capacity_kbps,
            srtt_ms: flow.srtt_ms,
            min_rtt_ms: flow.min_rtt_ms,
            queue_delay_ms: flow.queue_delay_ms,
            inflight_frames: flow.inflight_frames,
            inflight_bytes: flow.inflight_bytes,
            window_bytes: flow.window_bytes,
            ack_stalled: flow.ack_stalled,
            recovering: flow.recovering,
            active_frame_streams,
            last_report_frames: flow.last_report_frames,
            last_report_stalled: flow.last_report_stalled,
            loss_estimate_pct: flow.loss_estimate_pct,
            capture_wait_ms,
            capture_wait_max_ms,
            encode_ms,
            encode_max_ms,
            flow_wait_ms,
            flow_wait_max_ms,
            send_queue_ms,
            last_frame_bytes: s.last_frame_bytes,
            avg_frame_bytes: s.avg_frame_bytes.map_or(0, |v| v.round() as usize),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct HostPlatformSnapshot {
    pub hostname: String,
    pub os: String,
    pub version: String,
    pub platform: String,
    pub session_kind: String,
    pub audio_enabled: bool,
    pub mic_active: bool,
    pub awdl_active: Option<bool>,
    pub streams: Vec<HostStreamDebug>,
    pub codec_diagnostics: Vec<String>,
}

pub trait HostPlatformDebug: Send + Sync + 'static {
    fn snapshot(&self) -> HostPlatformSnapshot;
}

#[derive(Debug, Clone)]
pub struct HostDirectState {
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
    pub nat_type: Option<String>,
    pub port_mapped_addr: Option<String>,
    pub direct_method: Option<String>,
    pub prflx_discovered: u32,
    pub active_direct_kind: Option<String>,
    pub alt_direct_peer_addr: Option<String>,
    pub alt_direct_kind: Option<String>,
    pub selector_alt_direct_rtt_ms: Option<f64>,
    pub selector_relay_score_ms: Option<f64>,
    pub selector_direct_score_ms: Option<f64>,
    pub selector_alt_direct_score_ms: Option<f64>,
}

impl Default for HostDirectState {
    fn default() -> Self {
        Self {
            enabled: false,
            state: "disabled_proxy".into(),
            round: 0,
            failures: 0,
            observed_addr: None,
            local_candidates: Vec::new(),
            peer_candidates: Vec::new(),
            media_path: "relay".into(),
            selector_relay_rtt_ms: None,
            selector_direct_rtt_ms: None,
            direct_peer_addr: None,
            nat_type: None,
            port_mapped_addr: None,
            direct_method: None,
            prflx_discovered: 0,
            active_direct_kind: None,
            alt_direct_peer_addr: None,
            alt_direct_kind: None,
            selector_alt_direct_rtt_ms: None,
            selector_relay_score_ms: None,
            selector_direct_score_ms: None,
            selector_alt_direct_score_ms: None,
        }
    }
}

impl HostDirectState {
    pub fn into_proto(
        self,
        direct_quic: Option<QuicLinkStats>,
        alt_direct_quic: Option<QuicLinkStats>,
    ) -> HostDirectDebug {
        HostDirectDebug {
            enabled: self.enabled,
            state: self.state,
            round: self.round,
            failures: self.failures,
            observed_addr: self.observed_addr,
            local_candidates: self.local_candidates,
            peer_candidates: self.peer_candidates,
            media_path: self.media_path,
            selector_relay_rtt_ms: self.selector_relay_rtt_ms,
            selector_direct_rtt_ms: self.selector_direct_rtt_ms,
            direct_peer_addr: self.direct_peer_addr,
            direct_quic,
            nat_type: self.nat_type,
            port_mapped_addr: self.port_mapped_addr,
            direct_method: self.direct_method,
            prflx_discovered: self.prflx_discovered,
            active_direct_kind: self.active_direct_kind,
            alt_direct_peer_addr: self.alt_direct_peer_addr,
            alt_direct_kind: self.alt_direct_kind,
            alt_direct_quic,
            selector_alt_direct_rtt_ms: self.selector_alt_direct_rtt_ms,
            selector_relay_score_ms: self.selector_relay_score_ms,
            selector_direct_score_ms: self.selector_direct_score_ms,
            selector_alt_direct_score_ms: self.selector_alt_direct_score_ms,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ControllerDirectState {
    pub observed_addr: Option<String>,
    pub local_candidates: Vec<String>,
    pub peer_candidates: Vec<String>,
    pub direct_peer_addr: Option<String>,
    pub nat_type: Option<String>,
    pub port_mapped_addr: Option<String>,
    pub direct_method: Option<String>,
    pub prflx_discovered: u32,
    pub active_direct_kind: Option<String>,
    pub alt_direct_peer_addr: Option<String>,
    pub alt_direct_kind: Option<String>,
}

#[derive(Debug, Default)]
struct MergeDebugInner {
    stream: u8,
    held_frames: usize,
    held_bytes: usize,
    reorder_wait: TimingMetric,
    lost_reports: u64,
    keyframe_requests: u64,
    skipped_frames: u64,
    stalled_frames: u64,
    delivered_frames: u64,
}

#[derive(Debug, Clone, Default)]
pub struct MergeDebug(Arc<Mutex<MergeDebugInner>>);

impl MergeDebug {
    pub fn new(stream: u8) -> Self {
        Self(Arc::new(Mutex::new(MergeDebugInner {
            stream,
            ..Default::default()
        })))
    }

    pub fn set_held(&self, held_frames: usize, held_bytes: usize) {
        let mut s = self.0.lock().unwrap();
        s.held_frames = held_frames;
        s.held_bytes = held_bytes;
    }

    pub fn on_delivered(&self, wait_ms: f64, held_frames: usize, held_bytes: usize) {
        let mut s = self.0.lock().unwrap();
        s.reorder_wait.record(wait_ms);
        s.delivered_frames += 1;
        s.held_frames = held_frames;
        s.held_bytes = held_bytes;
    }

    pub fn on_skipped(&self, held_frames: usize, held_bytes: usize) {
        let mut s = self.0.lock().unwrap();
        s.skipped_frames += 1;
        s.held_frames = held_frames;
        s.held_bytes = held_bytes;
    }

    pub fn on_lost(&self) {
        self.0.lock().unwrap().lost_reports += 1;
    }

    pub fn on_keyframe(&self) {
        self.0.lock().unwrap().keyframe_requests += 1;
    }

    pub fn on_stalled(&self) {
        self.0.lock().unwrap().stalled_frames += 1;
    }

    pub fn snapshot(&self) -> ControllerStreamDebug {
        let mut s = self.0.lock().unwrap();
        let (avg, max) = s.reorder_wait.snapshot();
        ControllerStreamDebug {
            stream: s.stream,
            held_frames: s.held_frames,
            held_bytes: s.held_bytes,
            reorder_wait_avg_ms: avg.unwrap_or(0.0),
            reorder_wait_max_ms: max.unwrap_or(0.0),
            lost_reports: s.lost_reports,
            keyframe_requests: s.keyframe_requests,
            skipped_frames: s.skipped_frames,
            stalled_frames: s.stalled_frames,
            delivered_frames: s.delivered_frames,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_metric_computes_ema_and_rolling_max() {
        let mut m = TimingMetric::default();
        let t0 = Instant::now();
        m.record_at(10.0, t0);
        m.record_at(20.0, t0 + Duration::from_millis(10));
        let (avg, max) = m.snapshot_at(t0 + Duration::from_millis(20));
        assert!((avg.unwrap() - 12.0).abs() < 1e-6);
        assert_eq!(max, Some(20.0));

        let (avg_after, max_after) = m.snapshot_at(t0 + Duration::from_secs(6));
        assert!((avg_after.unwrap() - 12.0).abs() < 1e-6);
        assert_eq!(max_after, None);
    }

    #[test]
    fn canonical_addr_unmaps_v4_in_v6() {
        let a: SocketAddr = "[::ffff:192.0.2.5]:4433".parse().unwrap();
        assert_eq!(canonical_addr(a), "192.0.2.5:4433");
    }
}
