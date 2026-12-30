use airhand_link::flow::{FlowState as Flow, frame_bytes};
use airhand_link::refs::{KeyframeGate, recover_wait};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use airhand_proto::debug::HostStreamDebug;
use airhand_proto::media::{self, VideoHeader};
use airhand_proto::session::{Codec, EncoderInfo, QualitySettings};
use bytes::Bytes;
use serde::Serialize;
use serde_json::json;
use tokio::sync::mpsc;
use tracing::{debug, info};

use super::riv;
use crate::queue::Queue;
use riv_hybrid::{Size, VideoSet};

pub const QUEUE: usize = airhand_link::flow::MAX_WINDOW as usize;

pub struct VideoHub {
    encoder: Mutex<riv::Encoder>,
    encoders: VideoSet,
    supports_riv: bool,
    st: Mutex<State>,
    cv: Condvar,
    events: Arc<Queue<String>>,
}

struct State {
    sessions: HashMap<u64, Out>,
    settings: QualitySettings,
    version: u32,
    told_version: u32,
    told_kbps: u32,
    force_key: bool,
    seq: u32,
    config: Vec<u8>,
    last_codec: Option<Codec>,
    last_width: u16,
    last_height: u16,
}

struct Out {
    tx: mpsc::Sender<Bytes>,
    flow: Flow,
    settings: QualitySettings,
    need_key: bool,
    last_key: u32,
    last_key_at: Option<Instant>,
    key_gate: KeyframeGate,
    frame_times: VecDeque<Instant>,
    last_frame_bytes: usize,
    avg_frame_bytes: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tick {
    pub version: u32,
    pub fps: u8,
    pub max_short: u16,
    pub codec: Codec,
    pub riv_video: Option<Codec>,
    pub kbps: u32,
    pub key: bool,
}

impl VideoHub {
    pub fn new(events: Arc<Queue<String>>, codecs: &[Codec]) -> Self {
        let settings = QualitySettings::default();
        Self {
            encoder: Mutex::default(),
            encoders: riv::supported(codecs),
            supports_riv: codecs.contains(&Codec::Riv),
            st: Mutex::new(State {
                sessions: HashMap::new(),
                settings,
                version: 1,
                told_version: 0,
                told_kbps: 0,
                force_key: false,
                seq: 0,
                config: Vec::new(),
                last_codec: None,
                last_width: 0,
                last_height: 0,
            }),
            cv: Condvar::new(),
            events,
        }
    }

    fn report_active(&self, active: bool) {
        if !active && let Ok(mut encoder) = self.encoder.try_lock() {
            *encoder = Default::default();
        }
        info!(active, "video wanted");
        self.events
            .push(json!({ "type": "video", "active": active }).to_string());
    }

    /// 握手和后续更新走同一路径。暂停的会话保留自己的发送端，但退出共享编码和分发；
    /// 最后一个观看者暂停时通知平台停采集，恢复时和新加入一样等关键帧。
    pub fn set_settings(&self, id: u64, tx: &mpsc::Sender<Bytes>, settings: QualitySettings) {
        if settings.video_paused {
            return self.remove(id);
        }
        let mut settings = settings.sanitized();
        if settings.codec == Codec::Riv && !self.supports_riv {
            settings.codec = Codec::H264;
            settings.riv_video_mask = 0;
        }

        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        let first = st.sessions.is_empty();
        if let Some(o) = st.sessions.get_mut(&id) {
            o.settings = settings;
        } else {
            st.sessions.insert(
                id,
                Out {
                    tx: tx.clone(),
                    flow: Flow::default(),
                    settings,
                    need_key: true,
                    last_key: 0,
                    last_key_at: None,
                    key_gate: KeyframeGate::default(),
                    frame_times: VecDeque::new(),
                    last_frame_bytes: 0,
                    avg_frame_bytes: None,
                },
            );
            st.force_key = true;
        }
        st.merge_settings();
        // 和 remove 在同一把锁下发状态，避免不同会话同时暂停、恢复时通知颠倒。
        if first {
            self.report_active(true);
        }
        drop(st);
        self.cv.notify_all();
    }

    #[cfg(test)]
    fn add(&self, id: u64, tx: mpsc::Sender<Bytes>) {
        self.set_settings(id, &tx, QualitySettings::default());
    }

    pub fn remove(&self, id: u64) {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        if st.sessions.remove(&id).is_none() {
            return;
        }
        st.merge_settings();
        if st.sessions.is_empty() {
            self.report_active(false);
        }
        drop(st);
        self.cv.notify_all();
    }

    pub fn ack(&self, id: u64, seq: u32, arrived: Option<u64>) {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        let frame = st.frame_bytes();
        if let Some(o) = st.sessions.get_mut(&id) {
            o.flow.on_ack(seq, arrived);
            if o.need_key && o.flow.can_send(frame) {
                st.force_key = true;
            }
        }
        drop(st);
        self.cv.notify_all();
    }

    pub fn path_changed(&self, id: u64, lost: bool) {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(o) = st.sessions.get_mut(&id) {
            o.flow.path_changed(lost);
            if lost {
                o.need_key = true;
                st.force_key = true;
            }
        }
        drop(st);
        self.cv.notify_all();
    }

    pub fn ack_stalled(&self, id: u64) -> bool {
        self.st
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sessions
            .get(&id)
            .is_some_and(|o| o.flow.ack_stalled())
    }

    pub fn request_keyframe(&self, id: u64, after: Option<u32>) {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        let Some(o) = st.sessions.get(&id) else {
            return;
        };
        let sent = o.last_key;
        if let Some(after) = after
            && sent != 0
            && sent.wrapping_sub(after) as i32 > 0
        {
            return;
        }
        st.force_key = true;
    }

    pub fn lost(&self, id: u64, decoded: u32) -> bool {
        self.lost_at(id, decoded, Instant::now())
    }

    fn lost_at(&self, id: u64, decoded: u32, now: Instant) -> bool {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        let Some(o) = st.sessions.get_mut(&id) else {
            return false;
        };
        let srtt = Some(o.flow.rtt().0).filter(|r| *r > 0.0).unwrap_or(100.0);
        let in_flight = o.last_key != 0
            && o.last_key.wrapping_sub(decoded) as i32 > 0
            && o.last_key_at
                .is_some_and(|t| now.saturating_duration_since(t) < recover_wait(srtt));
        if in_flight || !o.key_gate.confirm(decoded, now) {
            return false;
        }
        o.flow.abandon(decoded);
        o.need_key = true;
        st.force_key = true;
        drop(st);
        self.cv.notify_all();
        true
    }

    pub fn feedback(&self, id: u64, fb: airhand_proto::session::VideoReport) {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(o) = st.sessions.get_mut(&id) {
            o.flow.feedback(fb, Instant::now());
        }
        drop(st);
        self.cv.notify_all();
    }

    pub fn tick(&self) -> Option<Tick> {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        let kbps = st.kbps();
        if st.version == st.told_version && kbps == st.told_kbps && !st.force_key {
            return None;
        }
        st.told_version = st.version;
        st.told_kbps = kbps;
        let key = std::mem::take(&mut st.force_key);
        Some(Tick {
            version: st.version,
            fps: st.settings.fps,
            max_short: st.settings.max_short,
            codec: st.settings.codec,
            riv_video: riv::Format::new(st.settings, self.encoders).and_then(riv::Format::layer),
            kbps,
            key,
        })
    }

    pub fn wait_window(&self, timeout: Duration) -> bool {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        let was_active = !st.sessions.is_empty();
        let before = st.sessions.len();
        st.sessions.retain(|_, o| !o.tx.is_closed());
        if st.sessions.len() != before {
            st.merge_settings();
        }
        if was_active && st.sessions.is_empty() {
            self.report_active(false);
        }
        let (mut st, _) = self
            .cv
            .wait_timeout_while(st, timeout, |s| !s.window_open())
            .unwrap_or_else(|e| e.into_inner());
        let open = st.window_open();
        if !open {
            for o in st.sessions.values_mut() {
                o.flow.note_blocked();
            }
        }
        open
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push(
        &self,
        data: &[u8],
        key: bool,
        config: bool,
        capture_us: u64,
        codec: Codec,
        width: u16,
        height: u16,
    ) {
        let mut encoder = self.encoder.lock().unwrap();
        let mut st = self.st.lock().unwrap();
        if st.sessions.is_empty() {
            *encoder = Default::default();
            return;
        }
        let format = riv::Format::new(st.settings, self.encoders);
        if format.is_some_and(|f| f.layer() != Some(codec)) {
            return;
        }
        if config {
            st.config.clear();
            st.config.extend_from_slice(data);
            return;
        }
        if let Some(format) = format {
            let config = st.prefix(codec, key, data);
            let frame = Size::new(width.into(), height.into())
                .and_then(|size| encoder.hardware(format, size, capture_us, key, config, data));
            match frame {
                Ok(Some(packet)) => self.publish(
                    &mut st,
                    &packet.data,
                    packet.key,
                    capture_us,
                    Codec::Riv,
                    width,
                    height,
                ),
                Ok(None) => {}
                Err(_) => st.force_key = true,
            }
        } else {
            self.publish(&mut st, data, key, capture_us, codec, width, height);
        }
    }

    /// True means a desktop update or HOLD. False lets the platform encode
    /// the same sample with its hardware codec instead, if one was negotiated.
    pub fn screen(
        &self,
        src: riv::Pixels<'_>,
        width: u16,
        height: u16,
        capture_us: u64,
        key: bool,
        only_core: bool,
    ) -> bool {
        let Ok(size) = Size::new(width.into(), height.into()) else {
            return false;
        };
        let mut encoder = self.encoder.lock().unwrap();
        let (format, kbps, version) = {
            let st = self.st.lock().unwrap();
            let Some(mut format) = riv::Format::new(st.settings, self.encoders) else {
                return false;
            };
            if only_core {
                format.video = None;
            }
            if st.sessions.is_empty() {
                *encoder = Default::default();
                return false;
            }
            (format, st.kbps(), st.version)
        };
        let result = encoder.screen(format, size, capture_us, key, kbps, src);
        let mut st = self.st.lock().unwrap();
        if st.version != version || st.sessions.is_empty() {
            *encoder = Default::default();
            st.force_key = true;
            return false;
        }
        match result {
            Ok(Some(packet)) => self.publish(
                &mut st,
                &packet.data,
                packet.key,
                capture_us,
                Codec::Riv,
                width,
                height,
            ),
            Ok(None) => {}
            Err(_) => return false,
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn publish(
        &self,
        st: &mut State,
        data: &[u8],
        key: bool,
        capture_us: u64,
        codec: Codec,
        width: u16,
        height: u16,
    ) {
        st.last_codec = Some(codec);
        st.last_width = width;
        st.last_height = height;
        let previous = st.seq;
        st.seq = st.seq.wrapping_add(1);
        let seq = st.seq;
        let header = VideoHeader {
            seq,
            stream: 0,
            key,
            codec,
            width,
            height,
            capture_us,
            reference: (!key && previous != 0).then_some(previous),
        };
        let config = st.prefix(codec, key, data);
        let bytes = Bytes::from(media::frame(&header.encode(), &[config, data]));
        let mut want_key = false;
        let mut closed = Vec::new();
        let now = Instant::now();
        let frame_len = bytes.len().saturating_sub(4);
        for (id, o) in st.sessions.iter_mut() {
            if !o.flow.can_send(bytes.len() - 4) {
                o.flow.note_blocked();
                o.need_key = true;
                continue;
            }
            if o.need_key && !key {
                want_key = true;
                continue;
            }
            match o.tx.try_send(bytes.clone()) {
                Ok(()) => {
                    o.need_key = false;
                    if key {
                        o.last_key = seq;
                        o.last_key_at = Some(now);
                        o.key_gate = KeyframeGate::default();
                    }
                    o.last_frame_bytes = frame_len;
                    o.avg_frame_bytes = Some(match o.avg_frame_bytes {
                        Some(prev) => prev * 0.85 + frame_len as f64 * 0.15,
                        None => frame_len as f64,
                    });
                    while o
                        .frame_times
                        .front()
                        .is_some_and(|t| now.saturating_duration_since(*t) > Duration::from_secs(2))
                    {
                        o.frame_times.pop_front();
                    }
                    o.frame_times.push_back(now);
                    o.flow.on_sent(seq, bytes.len() - 4);
                }
                Err(mpsc::error::TrySendError::Full(_)) => {
                    debug!(session = id, "video queue full, waiting for a keyframe");
                    o.need_key = true;
                    want_key = true;
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    closed.push(*id);
                }
            }
        }
        if want_key {
            st.force_key = true;
        }
        let became_empty = if closed.is_empty() {
            false
        } else {
            let had_sessions = !st.sessions.is_empty();
            for id in closed {
                st.sessions.remove(&id);
            }
            st.merge_settings();
            had_sessions && st.sessions.is_empty()
        };
        if became_empty {
            self.report_active(false);
            self.cv.notify_all();
        }
    }

    pub fn debug_stream(&self, id: u64, encoder: Option<&EncoderInfo>) -> Option<HostStreamDebug> {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        let (codec, width, height) = (st.last_codec, st.last_width, st.last_height);
        let o = st.sessions.get_mut(&id)?;
        let now = Instant::now();
        while o
            .frame_times
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) > Duration::from_secs(2))
        {
            o.frame_times.pop_front();
        }
        let encoded_fps = if o.frame_times.len() >= 2 {
            let span = now
                .saturating_duration_since(*o.frame_times.front().unwrap())
                .as_secs_f64();
            if span > 0.05 {
                (o.frame_times.len() - 1) as f64 / span
            } else {
                0.0
            }
        } else {
            0.0
        };
        let flow = o.flow.snapshot(now);
        let codec_name = encoder
            .map(|e| e.codec)
            .or(codec)
            .map(|c| format!("{c:?}").to_ascii_lowercase());
        Some(HostStreamDebug {
            stream: 0,
            display: 0,
            codec: codec_name,
            encoder_name: encoder.map(|e| e.name.clone()),
            hardware: encoder.map(|e| e.hardware),
            width: encoder.map_or(width as u32, |e| e.width),
            height: encoder.map_or(height as u32, |e| e.height),
            target_fps: o.settings.fps,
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
            active_frame_streams: 0,
            last_report_frames: flow.last_report_frames,
            last_report_stalled: flow.last_report_stalled,
            loss_estimate_pct: flow.loss_estimate_pct,
            capture_wait_ms: None,
            capture_wait_max_ms: None,
            encode_ms: None,
            encode_max_ms: None,
            flow_wait_ms: None,
            flow_wait_max_ms: None,
            send_queue_ms: None,
            last_frame_bytes: o.last_frame_bytes,
            avg_frame_bytes: o.avg_frame_bytes.map_or(0, |v| v.round() as usize),
        })
    }

    pub fn reset_config(&self) {
        *self.encoder.lock().unwrap() = Default::default();
        self.st
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .config
            .clear();
    }
}

fn has_parameter_sets(data: &[u8], codec: Codec) -> bool {
    let mut i = 0usize;
    let (mut has_vps, mut has_sps, mut has_pps) = (false, false, false);
    while i + 3 < data.len() {
        let sc = if i + 3 < data.len() && data[i..i + 4] == [0, 0, 0, 1] {
            4
        } else if data[i..i + 3] == [0, 0, 1] {
            3
        } else {
            i += 1;
            continue;
        };
        let Some(&h) = data.get(i + sc) else {
            break;
        };
        i += sc;
        match codec {
            Codec::H264 => match h & 0x1f {
                7 => has_sps = true,
                8 => has_pps = true,
                _ => {}
            },
            Codec::H265 => match (h >> 1) & 0x3f {
                32 => has_vps = true,
                33 => has_sps = true,
                34 => has_pps = true,
                _ => {}
            },
            Codec::AV1 | Codec::AV1High | Codec::Riv | Codec::Unknown(_) => return true,
        }
    }
    match codec {
        Codec::H264 => has_sps && has_pps,
        Codec::H265 => has_vps && has_sps && has_pps,
        Codec::AV1 | Codec::AV1High | Codec::Riv | Codec::Unknown(_) => true,
    }
}

impl State {
    fn prefix(&self, codec: Codec, key: bool, data: &[u8]) -> &[u8] {
        if key && matches!(codec, Codec::H264 | Codec::H265) && !has_parameter_sets(data, codec) {
            &self.config
        } else {
            &[]
        }
    }

    fn merge_settings(&mut self) {
        let mut all = self.sessions.values().map(|o| o.settings);
        let Some(mut s) = all.next() else { return };
        for other in all {
            s.fps = s.fps.max(other.fps);
            s.bitrate_kbps = s.bitrate_kbps.max(other.bitrate_kbps);
            s.max_short = match (s.max_short, other.max_short) {
                (0, n) | (n, 0) => n,
                (a, b) => a.min(b),
            };
            s.adaptive |= other.adaptive;
            if s.codec != other.codec {
                s.codec = Codec::H264;
            }
            s.riv_video_mask &= other.riv_video_mask;
        }
        if self.settings != s {
            self.force_key |= self.settings.codec != s.codec
                || self.settings.riv_video_mask != s.riv_video_mask
                || self.settings.fps != s.fps;
            self.settings = s;
            self.version = self.version.wrapping_add(1);
            info!(?s, "shared quality settings updated");
        }
        // 共享的编码器按合并后的码率编：每个会话都按它估计（码率变了从它重新开始，新加入的会话也是）
        for o in self.sessions.values_mut() {
            o.flow.set_target(s.bitrate_kbps, s.adaptive);
        }
    }

    /// 共享的编码器该用的码率：还在接收的会话里估计得最高的，慢的观看者不能把其它人的画质一起拉低
    /// （它跳帧，恢复后从关键帧重新加入）
    fn kbps(&self) -> u32 {
        let receiving = self.sessions.values().filter(|o| !o.need_key);
        receiving
            .map(|o| o.flow.bitrate_kbps())
            .max()
            .or_else(|| self.sessions.values().map(|o| o.flow.bitrate_kbps()).max())
            .unwrap_or(self.settings.bitrate_kbps)
    }

    fn frame_bytes(&self) -> usize {
        frame_bytes(self.kbps(), self.settings.fps)
    }

    fn window_open(&self) -> bool {
        let frame = self.frame_bytes();
        self.sessions.is_empty() || self.sessions.values().any(|o| o.flow.can_send(frame))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub() -> (VideoHub, Arc<Queue<String>>) {
        let events = Arc::new(Queue::new(64));
        (VideoHub::new(events.clone(), &[Codec::H264]), events)
    }

    #[test]
    fn riv_intersects_viewers_and_preserves_native_access_units() {
        let hub = VideoHub::new(
            Arc::new(Queue::new(64)),
            &[Codec::Riv, Codec::H265, Codec::H264],
        );
        let (a, mut rx) = mpsc::channel(QUEUE);
        let (b, _rx) = mpsc::channel(QUEUE);
        let quality = |mask: VideoSet| QualitySettings {
            codec: Codec::Riv,
            riv_video_mask: mask.bits(),
            ..Default::default()
        };
        hub.set_settings(1, &a, quality(VideoSet::ALL));
        assert_eq!(hub.tick().unwrap().riv_video, Some(Codec::H265));
        hub.set_settings(2, &b, quality(VideoSet::H264));
        let t = hub.tick().unwrap();
        assert_eq!(
            (t.codec, t.riv_video, t.key),
            (Codec::Riv, Some(Codec::H264), true)
        );
        hub.push(&[1], true, false, 0, Codec::H265, 320, 256);
        assert!(rx.try_recv().is_err(), "old hardware callback");
        let sps = [0, 0, 1, 0x67, 4, 5];
        let idr = [0, 0, 1, 0x65, 1];
        hub.push(&sps, false, true, 0, Codec::H264, 320, 256);
        let mut decoder = crate::riv::Decoder::default();
        for i in 1..=2 {
            hub.push(&idr, i == 1, false, i, Codec::H264, 320, 256);
            let bytes = rx.try_recv().unwrap();
            let h = VideoHeader::decode(&bytes[4..]).unwrap();
            assert_eq!(
                (h.codec, h.key, h.reference),
                (Codec::Riv, i == 1, (i == 2).then_some(1))
            );
            let data = media::payload(&bytes[4..]).unwrap();
            let u = decoder.decode(h.key, 320, 256, 16, data).unwrap();
            assert_eq!(
                &data[u[10] as usize..][..u[11] as usize],
                if h.key {
                    [sps.as_slice(), &idr].concat()
                } else {
                    idr.to_vec()
                }
            );
            hub.ack(1, h.seq, None);
            hub.ack(2, h.seq, None);
        }
        hub.set_settings(2, &b, quality(VideoSet::NONE));
        let t = hub.tick().unwrap();
        assert_eq!((t.codec, t.riv_video, t.key), (Codec::Riv, None, true));
        hub.push(&idr, true, false, 3, Codec::H264, 320, 256);
        assert!(rx.try_recv().is_err());
        hub.remove(2);
        assert_eq!(hub.tick().unwrap().riv_video, Some(Codec::H265));
    }

    #[test]
    fn riv_gl_uses_top_left_origin_and_holds_without_consuming_sequences() {
        let hub = VideoHub::new(Arc::new(Queue::new(64)), &[Codec::Riv, Codec::H264]);
        let (tx, mut rx) = mpsc::channel(QUEUE);
        hub.set_settings(
            1,
            &tx,
            QualitySettings {
                codec: Codec::Riv,
                riv_video_mask: 16,
                ..Default::default()
            },
        );
        hub.tick();
        let mut gl = vec![0; 320 * 256 * 4];
        let mut decoder = crate::riv::Decoder::default();
        let top = 255 * 320 * 4;
        gl[top..top + 3].copy_from_slice(&[1, 2, 3]);
        let send = |data: &[u8], t| hub.screen(riv::Pixels::Gl(data), 320, 256, t, false, false);
        assert!(send(&gl, 100));
        let first = decode(&rx.try_recv().unwrap());
        decoder.decode(true, 320, 256, 16, &first.data).unwrap();
        assert_eq!(&decoder.pixels()[..4], &[1, 2, 3, 255]);
        assert!(send(&gl, 101));
        hub.push(&[1], true, false, 99, Codec::H264, 320, 256);
        assert!(rx.try_recv().is_err());
        gl[top] = 15;
        assert!(send(&gl, 102));
        let next = decode(&rx.try_recv().unwrap());
        assert_eq!(
            (first.key, next.seq, next.key),
            (true, first.seq + 1, false)
        );
        decoder.decode(false, 320, 256, 16, &next.data).unwrap();
        assert_eq!(&decoder.pixels()[..4], &[15, 2, 3, 255]);
        hub.push(&[7], true, false, 103, Codec::H264, 320, 256);
        let video = decode(&rx.try_recv().unwrap());
        assert!(video.key);
        let u = decoder.decode(true, 320, 256, 16, &video.data).unwrap();
        assert_eq!(u[11], 1);
    }

    #[test]
    fn riv_nv12_accepts_padded_replaykit_planes_and_idle_refresh() {
        let hub = VideoHub::new(Arc::new(Queue::new(64)), &[Codec::Riv]);
        let (tx, mut rx) = mpsc::channel(QUEUE);
        hub.set_settings(
            1,
            &tx,
            QualitySettings {
                codec: Codec::Riv,
                ..Default::default()
            },
        );
        let y = vec![217; 384 * 256];
        let uv = vec![128; 384 * 128];
        let mut decoder = crate::riv::Decoder::default();
        for t in 0..2 {
            assert!(hub.screen(
                riv::Pixels::Nv12 {
                    y: &y,
                    y_stride: 384,
                    uv: &uv,
                    uv_stride: 384
                },
                320,
                256,
                t,
                true,
                true
            ));
            let packet = decode(&rx.try_recv().unwrap());
            assert!(packet.key);
            decoder.decode(true, 320, 256, 0, &packet.data).unwrap();
            assert_eq!(decoder.pixels().len(), 320 * 256 * 4);
            for p in decoder.pixels().as_chunks::<4>().0 {
                // Full-range YUV to RGB conversion rounds differently on SIMD backends.
                assert!(p[..3].iter().all(|&c| c.abs_diff(217) <= 1));
                assert_eq!(p[3], 255);
            }
        }
    }

    struct Frame {
        seq: u32,
        key: bool,
        data: Vec<u8>,
    }

    fn decode(b: &Bytes) -> Frame {
        assert_eq!(
            u32::from_le_bytes(b[..4].try_into().unwrap()) as usize,
            b.len() - 4
        );
        let h = VideoHeader::decode(&b[4..]).unwrap();
        Frame {
            seq: h.seq,
            key: h.key,
            data: b[4 + media::VIDEO_HEADER_LEN..].to_vec(),
        }
    }

    #[test]
    fn new_sessions_start_from_a_keyframe() {
        let (hub, events) = hub();
        let (tx, mut rx) = mpsc::channel(QUEUE);
        hub.add(1, tx);
        assert_eq!(
            events.pop(Duration::ZERO).unwrap(),
            r#"{"active":true,"type":"video"}"#
        );
        let t = hub.tick().unwrap();
        assert!(t.key);
        assert_eq!(t.codec, Codec::H264);
        assert!(hub.tick().is_none());

        hub.push(
            &[0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3],
            false,
            true,
            0,
            Codec::H264,
            8,
            8,
        );
        hub.push(&[0, 0, 0, 1, 0x41, 9], false, false, 1, Codec::H264, 8, 8);
        assert!(rx.try_recv().is_err());
        hub.push(&[0, 0, 0, 1, 0x65, 9], true, false, 2, Codec::H264, 8, 8);
        let v = decode(&rx.try_recv().unwrap());
        assert!(v.key);
        assert_eq!(
            v.data,
            [
                0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9
            ]
        );
        hub.push(&[0, 0, 0, 1, 0x41, 9], false, false, 3, Codec::H264, 8, 8);
        let v2 = decode(&rx.try_recv().unwrap());
        assert_eq!(v2.seq, v.seq + 1);
        hub.push(
            &[
                0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65,
            ],
            true,
            false,
            4,
            Codec::H264,
            8,
            8,
        );
        assert_eq!(decode(&rx.try_recv().unwrap()).data.len(), 18);

        hub.remove(1);
        assert_eq!(
            events.pop(Duration::ZERO).unwrap(),
            r#"{"active":false,"type":"video"}"#
        );
    }

    fn big() -> Vec<u8> {
        vec![0; Flow::default().window_bytes() * 2 / 5]
    }

    #[test]
    fn inflight_window_blocks_until_acked() {
        let (hub, _) = hub();
        let (tx, mut rx) = mpsc::channel(QUEUE);
        hub.add(7, tx);
        hub.push(&big(), true, false, 0, Codec::AV1, 8, 8);
        assert!(hub.wait_window(Duration::ZERO));
        hub.push(&big(), false, false, 0, Codec::AV1, 8, 8);
        assert!(!hub.wait_window(Duration::from_millis(5)));
        hub.push(&big(), false, false, 0, Codec::AV1, 8, 8);
        let seqs: Vec<u32> = (0..2)
            .map(|_| decode(&rx.try_recv().unwrap()).seq)
            .collect();
        assert!(rx.try_recv().is_err());
        let inflight = || hub.st.lock().unwrap().sessions[&7].flow.inflight();
        hub.ack(7, seqs[1] + 100, None);
        hub.ack(7, seqs[0], None);
        hub.ack(7, seqs[0], None);
        assert_eq!(inflight(), 1);
        hub.ack(7, seqs[1], None);
        assert_eq!(inflight(), 0);
        assert!(hub.wait_window(Duration::ZERO));
    }

    #[test]
    fn a_lost_path_restarts_the_viewer_from_a_keyframe() {
        let (hub, _) = hub();
        let (tx, mut rx) = mpsc::channel(QUEUE);
        hub.add(1, tx);
        let _ = hub.tick();
        hub.push(&big(), true, false, 0, Codec::AV1, 8, 8);
        hub.push(&big(), false, false, 0, Codec::AV1, 8, 8);
        assert!(!hub.wait_window(Duration::ZERO));
        for _ in 0..2 {
            rx.try_recv().unwrap();
        }
        hub.path_changed(1, true);
        assert!(hub.wait_window(Duration::ZERO));
        assert!(hub.tick().unwrap().key);
        hub.push(&[1], false, false, 0, Codec::AV1, 8, 8);
        assert!(rx.try_recv().is_err(), "delta frames after a lost path");
        hub.push(&[2], true, false, 0, Codec::AV1, 8, 8);
        assert!(decode(&rx.try_recv().unwrap()).key);
    }

    #[test]
    fn keyframe_requests_already_answered_are_ignored() {
        let (hub, _) = hub();
        let (tx, mut rx) = mpsc::channel(QUEUE);
        hub.add(1, tx);
        let _ = hub.tick();
        hub.push(&[1], true, false, 0, Codec::AV1, 8, 8);
        let k = decode(&rx.try_recv().unwrap()).seq;
        hub.request_keyframe(1, Some(k.wrapping_sub(1)));
        assert!(hub.tick().is_none());
        hub.request_keyframe(1, Some(k));
        assert!(hub.tick().unwrap().key);
        hub.request_keyframe(1, None);
        assert!(hub.tick().unwrap().key);
    }

    #[test]
    fn a_lost_frame_restarts_the_viewer_from_a_keyframe() {
        let (hub, _) = hub();
        let (tx, mut rx) = mpsc::channel(QUEUE);
        hub.add(1, tx);
        let _ = hub.tick();
        hub.push(&[1], true, false, 0, Codec::AV1, 8, 8);
        hub.push(&[2], false, false, 0, Codec::AV1, 8, 8);
        hub.push(&[3], false, false, 0, Codec::AV1, 8, 8);
        let frames: Vec<VideoHeader> = (0..3)
            .map(|_| VideoHeader::decode(&rx.try_recv().unwrap()[4..]).unwrap())
            .collect();
        assert_eq!(frames[0].reference, None);
        assert_eq!(frames[1].reference, Some(frames[0].seq));
        assert_eq!(frames[2].reference, Some(frames[1].seq));
        let inflight = || hub.st.lock().unwrap().sessions[&1].flow.inflight();
        assert_eq!(inflight(), 3);
        assert!(!hub.lost(1, frames[0].seq));
        assert_eq!(inflight(), 3);
        assert!(hub.tick().is_none());
        let again = Instant::now() + airhand_link::refs::KEY_REPEAT_MIN;
        assert!(hub.lost_at(1, frames[0].seq, again));
        assert_eq!(inflight(), 1);
        assert!(hub.tick().unwrap().key);
        hub.push(&[4], false, false, 0, Codec::AV1, 8, 8);
        assert!(rx.try_recv().is_err(), "delta frames before the keyframe");
        hub.push(&[5], true, false, 0, Codec::AV1, 8, 8);
        let key = decode(&rx.try_recv().unwrap());
        assert!(key.key);
        let _ = hub.tick();
        assert!(!hub.lost(1, frames[0].seq));
        assert!(hub.tick().is_none());
        assert!(!hub.lost(2, 0), "unknown session");
    }

    #[test]
    fn heavy_loss_lowers_the_shared_bitrate() {
        let (hub, _) = hub();
        let (tx, _rx) = mpsc::channel(QUEUE);
        hub.add(1, tx);
        let before = hub.tick().unwrap().kbps;
        let report = airhand_proto::session::VideoReport {
            frames: 60,
            stalled: 30,
        };
        hub.feedback(1, report);
        assert_eq!(hub.tick().unwrap().kbps, before * 3 / 4);
        hub.feedback(2, report);
    }

    #[test]
    fn full_queue_drops_to_the_next_keyframe() {
        let (hub, _) = hub();
        let (tx, mut rx) = mpsc::channel(1);
        hub.add(1, tx);
        let _ = hub.tick();
        hub.push(&[1], true, false, 0, Codec::AV1, 8, 8);
        hub.push(&[2], false, false, 0, Codec::AV1, 8, 8);
        assert!(hub.tick().unwrap().key);
        rx.try_recv().unwrap();
        hub.push(&[3], false, false, 0, Codec::AV1, 8, 8);
        assert!(rx.try_recv().is_err());
        hub.push(&[4], true, false, 0, Codec::AV1, 8, 8);
        assert_eq!(decode(&rx.try_recv().unwrap()).data, [4]);
    }

    #[test]
    fn closed_subscriber_cannot_block_new_session() {
        let (hub, _) = hub();
        let (tx, rx) = mpsc::channel(QUEUE);
        hub.add(1, tx);
        for i in 0..3 {
            hub.push(&big(), i == 0, false, 0, Codec::AV1, 8, 8);
        }
        assert!(!hub.wait_window(Duration::ZERO));
        drop(rx);
        let (tx, _rx) = mpsc::channel(QUEUE);
        hub.add(2, tx);
        assert!(hub.wait_window(Duration::ZERO));
    }

    #[test]
    fn settings_changes_are_reported_once() {
        let (hub, _) = hub();
        let (tx, _rx) = mpsc::channel(QUEUE);
        hub.add(1, tx.clone());
        let first = hub.tick().unwrap();
        assert_eq!(first.kbps, 4000);
        assert!(hub.tick().is_none());
        hub.set_settings(
            1,
            &tx,
            QualitySettings {
                fps: 60,
                bitrate_kbps: 8000,
                max_short: 720,
                adaptive: false,
                codec: Codec::H265,
                ..Default::default()
            },
        );
        let t = hub.tick().unwrap();
        assert_eq!(
            (t.fps, t.kbps, t.max_short, t.codec),
            (60, 8000, 720, Codec::H265)
        );
        assert!(t.version > first.version);
        assert!(hub.tick().is_none());
    }

    #[test]
    fn slow_viewer_does_not_block_fast_viewer_and_recovers_at_a_keyframe() {
        let (hub, _) = hub();
        let (fast, mut fast_rx) = mpsc::channel(QUEUE);
        let (slow, mut slow_rx) = mpsc::channel(QUEUE);
        hub.add(1, fast);
        hub.add(2, slow);
        let _ = hub.tick();
        for i in 0..12 {
            assert!(hub.wait_window(Duration::ZERO));
            hub.push(&big(), i == 0, false, i, Codec::H264, 8, 8);
            hub.ack(1, decode(&fast_rx.try_recv().unwrap()).seq, None);
        }
        let mut last = 0;
        for _ in 0..2 {
            last = decode(&slow_rx.try_recv().unwrap()).seq;
        }
        assert!(
            slow_rx.try_recv().is_err(),
            "slow viewer stays within its window"
        );
        assert!(
            hub.tick().is_none(),
            "a stalled viewer must not cause a keyframe storm"
        );
        hub.ack(2, last, None);
        assert!(hub.tick().unwrap().key);
        hub.push(&[2], false, false, 12, Codec::H264, 8, 8);
        assert!(
            slow_rx.try_recv().is_err(),
            "delta frames after a gap are not decodable"
        );
        hub.push(&[3], true, false, 13, Codec::H264, 8, 8);
        assert!(decode(&slow_rx.try_recv().unwrap()).key);
    }

    #[test]
    fn viewers_keep_their_settings_and_share_a_decodable_format() {
        let (hub, _) = hub();
        let (a, _ar) = mpsc::channel(QUEUE);
        let (b, _br) = mpsc::channel(QUEUE);
        let foreground = QualitySettings {
            fps: 60,
            codec: Codec::AV1,
            max_short: 1080,
            ..Default::default()
        };
        hub.set_settings(1, &a, foreground);
        hub.set_settings(
            2,
            &b,
            QualitySettings {
                fps: 5,
                codec: Codec::H264,
                max_short: 720,
                ..Default::default()
            },
        );
        let settings = hub.tick().unwrap();
        assert_eq!(
            (settings.fps, settings.codec, settings.max_short),
            (60, Codec::H264, 720)
        );
        hub.set_settings(
            2,
            &b,
            QualitySettings {
                fps: 5,
                codec: Codec::H265,
                max_short: 720,
                ..Default::default()
            },
        );
        assert_eq!(hub.st.lock().unwrap().settings.codec, Codec::H264);
        hub.remove(2);
        assert_eq!(hub.st.lock().unwrap().settings, foreground);
    }

    #[test]
    fn paused_viewers_leave_the_shared_encoder_and_resume_on_a_keyframe() {
        let (hub, events) = hub();
        let (a, mut ar) = mpsc::channel(QUEUE);
        let (b, mut br) = mpsc::channel(QUEUE);
        let active = QualitySettings::default();
        let paused = QualitySettings {
            video_paused: true,
            fps: 5,
            bitrate_kbps: 417,
            max_short: 360,
            codec: Codec::H265,
            ..active
        };
        let event = || events.pop(Duration::ZERO);
        // 重连时已经暂停，不要先启动采集。
        hub.set_settings(1, &a, paused);
        assert!(event().is_none());
        hub.set_settings(2, &b, active);
        assert_eq!(event().unwrap(), r#"{"active":true,"type":"video"}"#);
        hub.set_settings(1, &a, active);
        assert!(hub.tick().unwrap().key);
        hub.push(&[1], true, false, 0, Codec::H264, 8, 8);
        let first = decode(&ar.try_recv().unwrap()).seq;
        br.try_recv().unwrap();
        hub.set_settings(1, &a, paused);
        hub.request_keyframe(1, None);
        assert!(
            hub.tick().is_none(),
            "暂停不改变另一观看者的画质或请求关键帧"
        );
        assert!(event().is_none());
        hub.push(&[2], false, false, 1, Codec::H264, 8, 8);
        assert!(ar.try_recv().is_err());
        assert_eq!(decode(&br.try_recv().unwrap()).data, [2]);
        hub.set_settings(2, &b, paused);
        assert_eq!(event().unwrap(), r#"{"active":false,"type":"video"}"#);
        hub.set_settings(1, &a, active);
        assert_eq!(event().unwrap(), r#"{"active":true,"type":"video"}"#);
        assert!(hub.tick().unwrap().key);
        hub.push(&[3], false, false, 2, Codec::H264, 8, 8);
        assert!(ar.try_recv().is_err());
        hub.push(&[4], true, false, 3, Codec::H264, 8, 8);
        let resumed = decode(&ar.try_recv().unwrap());
        assert!(resumed.key && resumed.seq > first);
        assert!(br.try_recv().is_err());
    }

    #[test]
    fn parameter_set_detection() {
        assert!(has_parameter_sets(
            &[0, 0, 1, 0x67, 0x42, 0, 0, 1, 0x68, 0xce],
            Codec::H264
        ));
        assert!(!has_parameter_sets(&[0, 0, 1, 0x67, 0x42], Codec::H264));
        assert!(!has_parameter_sets(&[0, 0, 1, 0x65], Codec::H264));
        assert!(has_parameter_sets(
            &[
                0, 0, 0, 1, 0x46, 0x10, 0, 0, 0, 1, 0x40, 0x01, 0, 0, 1, 0x42, 0x01, 0, 0, 0, 1,
                0x44, 0x01, 0, 0, 0, 1, 0x26, 0x01,
            ],
            Codec::H265
        ));
        assert!(!has_parameter_sets(
            &[0, 0, 0, 1, 0x40, 1, 0, 0, 0, 1, 0x42, 1],
            Codec::H265
        ));
        assert!(!has_parameter_sets(&[0, 0, 0, 1, 0x26, 1], Codec::H265));
        assert!(!has_parameter_sets(&[1, 2, 3], Codec::H264));
    }

    #[test]
    fn resubscribe_does_not_duplicate_active_event() {
        let events = Arc::new(Queue::new(16));
        let hub = VideoHub::new(events.clone(), &[Codec::H264]);
        let (tx1, _rx1) = mpsc::channel(4);
        hub.set_settings(1, &tx1, QualitySettings::default());
        assert_eq!(
            events.pop(Duration::ZERO).unwrap(),
            r#"{"active":true,"type":"video"}"#
        );

        let (tx2, _rx2) = mpsc::channel(4);
        hub.set_settings(1, &tx2, QualitySettings::default());
        assert!(events.pop(Duration::ZERO).is_none());
    }

    #[test]
    fn closed_session_is_pruned_and_emits_inactive_on_push() {
        let events = Arc::new(Queue::new(16));
        let hub = VideoHub::new(events.clone(), &[Codec::H264]);
        let (tx1, rx1) = mpsc::channel(4);
        let (tx2, rx2) = mpsc::channel(4);
        hub.set_settings(
            1,
            &tx1,
            QualitySettings {
                fps: 15,
                codec: Codec::H264,
                max_short: 720,
                ..Default::default()
            },
        );
        hub.set_settings(
            2,
            &tx2,
            QualitySettings {
                fps: 60,
                codec: Codec::H265,
                max_short: 1080,
                ..Default::default()
            },
        );
        assert_eq!(
            events.pop(Duration::ZERO).unwrap(),
            r#"{"active":true,"type":"video"}"#
        );

        drop(rx1);
        hub.push(
            b"\x00\x00\x00\x01\x67",
            true,
            false,
            10,
            Codec::H264,
            1280,
            720,
        );
        {
            let st = hub.st.lock().unwrap();
            assert_eq!(st.sessions.len(), 1);
            assert!(st.sessions.contains_key(&2));
            assert_eq!(st.settings.fps, 60);
        }
        assert!(events.pop(Duration::ZERO).is_none());

        drop(rx2);
        hub.push(
            b"\x00\x00\x00\x01\x67",
            true,
            false,
            20,
            Codec::H264,
            1280,
            720,
        );
        assert!(hub.st.lock().unwrap().sessions.is_empty());
        assert_eq!(
            events.pop(Duration::ZERO).unwrap(),
            r#"{"active":false,"type":"video"}"#
        );
    }
}
