use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use airhand_proto::session::{QualitySettings, VideoReport};

use crate::refs::{LtrReport, Plan, Refs};

pub const MAX_WINDOW: u32 = 32;
pub const MAX_INFLIGHT_BYTES: usize = 4 * 1024 * 1024;
pub const ACK_TIMEOUT: Duration = Duration::from_secs(20);
pub const MIN_RTT_WINDOW: Duration = Duration::from_secs(10);
pub const QUEUE_ALLOWANCE_MS: f64 = 50.0;
pub const QUEUE_HIGH_MS: f64 = 30.0;
pub const QUEUE_LOW_MS: f64 = 10.0;
pub const STANDING: usize = 3;
const DEFAULT_RTT_MS: f64 = 100.0;
const MIN_WINDOW_BYTES: usize = 16 * 1024;
const RATE_SPAN_US: u64 = 1_000_000;
const MIN_RATE_SPAN_US: u64 = 100_000;
pub const LOSS_HIGH: f64 = 0.10;
pub const LOSS_LOW: f64 = 0.02;
pub const LOSS_CUT_EVERY: Duration = Duration::from_secs(1);
const LOSS_TTL: Duration = Duration::from_secs(3);

pub fn frame_bytes(kbps: u32, fps: u8) -> usize {
    kbps as usize * 125 / fps.max(1) as usize
}

#[derive(Debug, Default)]
pub(crate) struct WindowMin(VecDeque<(f64, Instant)>);

impl WindowMin {
    pub(crate) fn push(&mut self, v: f64, now: Instant) {
        while self.0.back().is_some_and(|&(x, _)| x >= v) {
            self.0.pop_back();
        }
        self.0.push_back((v, now));
        while self.0.len() > 1
            && self
                .0
                .front()
                .is_some_and(|&(_, t)| now.saturating_duration_since(t) > MIN_RTT_WINDOW)
        {
            self.0.pop_front();
        }
    }

    pub(crate) fn get(&self) -> Option<f64> {
        self.0.front().map(|&(v, _)| v)
    }
}

#[derive(Debug, Clone, Copy)]
struct Sent {
    seq: u32,
    at: Instant,
    bytes: usize,
    before: u64,
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    arrived: u64,
    before: u64,
    queue: f64,
}

#[derive(Debug)]
pub struct FlowState {
    sent: u32,
    acked: u32,
    pending: VecDeque<Sent>,
    pending_bytes: usize,
    total: u64,
    sent_bytes: u64,
    srtt_ms: f64,
    min_rtt: WindowMin,
    epoch: Instant,
    min_owd: WindowMin,
    samples: VecDeque<Sample>,
    rate: Rate,
    adaptive: bool,
    blocked: bool,
    old_path: Option<u32>,
    refs: Refs,
    packets_per_frame: f64,
    last_report: Option<(Instant, VideoReport)>,
}

impl Default for FlowState {
    fn default() -> Self {
        Self {
            sent: 0,
            acked: 0,
            pending: VecDeque::new(),
            pending_bytes: 0,
            total: 0,
            sent_bytes: 0,
            srtt_ms: 0.0,
            min_rtt: WindowMin::default(),
            epoch: Instant::now(),
            min_owd: WindowMin::default(),
            samples: VecDeque::new(),
            rate: Rate::new(QualitySettings::default().bitrate_kbps),
            adaptive: true,
            blocked: false,
            old_path: None,
            refs: Refs::default(),
            packets_per_frame: 1.0,
            last_report: None,
        }
    }
}

impl FlowState {
    pub fn on_sent(&mut self, seq: u32, bytes: usize) {
        self.on_sent_at(seq, bytes, Instant::now());
    }

    fn on_sent_at(&mut self, seq: u32, bytes: usize, now: Instant) {
        self.packets_per_frame =
            0.9 * self.packets_per_frame + 0.1 * bytes.div_ceil(1200).max(1) as f64;
        if self.pending.is_empty() {
            self.acked = seq.wrapping_sub(1);
        }
        self.sent = seq;
        self.pending.push_back(Sent {
            seq,
            at: now,
            bytes,
            before: self.sent_bytes,
        });
        self.pending_bytes += bytes;
        self.total = self.total.saturating_add(bytes as u64);
        self.sent_bytes = self.sent_bytes.saturating_add(bytes as u64);
    }

    pub fn on_ack(&mut self, seq: u32, arrived: Option<u64>) {
        self.on_ack_at(seq, arrived, Instant::now());
    }

    fn on_ack_at(&mut self, seq: u32, arrived: Option<u64>, now: Instant) {
        if seq.wrapping_sub(self.acked) as i32 <= 0 || seq.wrapping_sub(self.sent) as i32 > 0 {
            return;
        }
        self.acked = seq;
        self.refs.acked(seq);
        let mut acked = None;
        while let Some(&f) = self.pending.front() {
            if f.seq.wrapping_sub(seq) as i32 > 0 {
                break;
            }
            self.pending.pop_front();
            self.pending_bytes -= f.bytes;
            if f.seq == seq {
                acked = Some(f);
            }
        }
        let Some(f) = acked else { return };
        if let Some(last) = self.old_path {
            if f.seq.wrapping_sub(last) as i32 <= 0 {
                return;
            }
            self.old_path = None;
        }
        let rtt = now.saturating_duration_since(f.at).as_secs_f64() * 1000.0;
        self.srtt_ms = if self.srtt_ms == 0.0 {
            rtt
        } else {
            self.srtt_ms * 0.875 + rtt * 0.125
        };
        self.min_rtt.push(rtt, now);
        if let Some(arrived) = arrived {
            self.on_arrival(f, arrived, now);
        }
    }

    fn on_arrival(&mut self, f: Sent, arrived: u64, now: Instant) {
        let sent = f.at.saturating_duration_since(self.epoch).as_secs_f64() * 1000.0;
        let owd = arrived as f64 / 1000.0 - sent;
        self.min_owd.push(owd, now);
        let queue = owd - self.min_owd.get().unwrap_or(owd);
        if self
            .samples
            .back()
            .is_some_and(|s| arrived.saturating_sub(s.arrived) > RATE_SPAN_US)
        {
            self.samples.clear();
        }
        self.samples.push_back(Sample {
            arrived,
            before: f.before,
            queue,
        });
        while self
            .samples
            .front()
            .is_some_and(|s| arrived.saturating_sub(s.arrived) > RATE_SPAN_US)
        {
            self.samples.pop_front();
        }
        let n = self.samples.len();
        if n < STANDING {
            return;
        }
        let standing = self
            .samples
            .range(n - STANDING..)
            .map(|s| s.queue)
            .fold(f64::INFINITY, f64::min);
        let signals = Signals {
            standing,
            busy: self.busy_kbps(),
            used: self.used_kbps(),
            srtt: self.srtt_ms,
            blocked: std::mem::take(&mut self.blocked),
        };
        if self.rate.update(now, signals) == Verdict::Rebase {
            self.min_owd = WindowMin::default();
            self.min_owd.push(owd, now);
            self.samples.clear();
        }
    }

    fn busy_kbps(&self) -> Option<f64> {
        let n = self.samples.len();
        let recent = self.samples.range(n.saturating_sub(STANDING + 1)..);
        let (mut bytes, mut us) = (0u64, 0u64);
        for (a, b) in recent.clone().zip(recent.skip(1)) {
            let gap = b.arrived.saturating_sub(a.arrived);
            if b.queue * 1000.0 >= gap as f64 {
                bytes += b.before.saturating_sub(a.before);
                us += gap;
            }
        }
        (us > 0 && bytes > 0).then(|| bytes as f64 * 8000.0 / us as f64)
    }

    fn used_kbps(&self) -> Option<f64> {
        let (first, last) = (self.samples.front()?, self.samples.back()?);
        let us = last.arrived.saturating_sub(first.arrived);
        (us >= MIN_RATE_SPAN_US)
            .then(|| last.before.saturating_sub(first.before) as f64 * 8000.0 / us as f64)
    }

    pub fn queue_delay(&self) -> Option<f64> {
        self.samples.back().map(|s| s.queue)
    }

    pub fn set_target(&mut self, kbps: u32, adaptive: bool) {
        if kbps != self.rate.target {
            self.rate = Rate::new(kbps);
        }
        self.adaptive = adaptive;
    }

    pub fn bitrate_kbps(&self) -> u32 {
        if self.adaptive {
            self.rate.applied
        } else {
            self.rate.target
        }
    }

    pub fn feedback(&mut self, report: VideoReport, now: Instant) {
        if report.is_empty() || report.stalled > report.frames {
            return;
        }
        let prior = self
            .last_report
            .replace((now, report))
            .filter(|(at, _)| now.saturating_duration_since(*at) < Duration::from_secs(1))
            .map(|(_, r)| r)
            .unwrap_or_default();
        let frames = u64::from(report.frames) + u64::from(prior.frames);
        if frames >= 20 {
            let stalled = u64::from(report.stalled) + u64::from(prior.stalled);
            let clean = 1.0 - stalled as f64 / frames as f64;
            self.rate
                .on_loss(1.0 - clean.powf(1.0 / self.packets_per_frame), now);
        }
    }

    pub fn frame_bytes(&self, fps: u8) -> usize {
        frame_bytes(self.bitrate_kbps(), fps)
    }

    pub fn inflight(&self) -> u32 {
        self.pending.len() as u32
    }

    pub fn ack_stalled(&self) -> bool {
        self.pending
            .front()
            .is_some_and(|f| f.at.elapsed() > ACK_TIMEOUT)
    }

    pub fn window_bytes(&self) -> usize {
        let rtt = self.min_rtt.get().unwrap_or_else(|| {
            // 高 RTT 下首个 ACK 到达前，按新路上实际已发送帧的时间跨度逐步放宽。
            // 等待窗口本身不增加额度；收到有效 ACK 后立即改用实测值。
            let first = self.pending.iter().find(|f| {
                self.old_path
                    .is_none_or(|last| f.seq.wrapping_sub(last) as i32 > 0)
            });
            first
                .zip(self.pending.back())
                .map_or(DEFAULT_RTT_MS, |(a, b)| {
                    let span = b.at.saturating_duration_since(a.at).as_secs_f64() * 1000.0;
                    // 首个关键帧可能占掉好几帧的额度，但单独一帧不能凭大小撑开窗口。
                    let key = a.bytes as f64 * 8.0 / self.rate.estimate;
                    (span + key.min(span)).clamp(DEFAULT_RTT_MS, 200.0)
                })
        });
        let bytes = self.rate.estimate * (rtt + QUEUE_ALLOWANCE_MS) / 8.0;
        (bytes as usize).clamp(MIN_WINDOW_BYTES, MAX_INFLIGHT_BYTES)
    }

    pub fn note_blocked(&mut self) {
        self.blocked = true;
    }

    pub fn can_send(&self, bytes: usize) -> bool {
        self.pending.is_empty()
            || (self.pending.len() < MAX_WINDOW as usize
                && self.pending_bytes.saturating_add(bytes) <= self.window_bytes())
    }

    pub fn abandon(&mut self, after: u32) {
        let before = self.pending.len();
        self.pending
            .retain(|f| f.seq.wrapping_sub(after) as i32 <= 0);
        if self.pending.len() != before {
            self.pending_bytes = self.pending.iter().map(|f| f.bytes).sum();
        }
    }

    pub fn lost(&mut self, decoded: u32, now: Instant) -> bool {
        let srtt = if self.srtt_ms > 0.0 {
            self.srtt_ms
        } else {
            DEFAULT_RTT_MS
        };
        if !self.refs.lost(decoded, srtt, now) {
            return false;
        }
        self.abandon(decoded);
        true
    }

    pub fn rtt(&self) -> (f64, f64) {
        (self.srtt_ms, self.min_rtt.get().unwrap_or(0.0))
    }

    pub fn stopped(&mut self) {
        self.pending.clear();
        self.pending_bytes = 0;
        self.acked = self.sent;
    }

    pub fn path_changed(&mut self, lost: bool) {
        self.min_rtt = WindowMin::default();
        self.min_owd = WindowMin::default();
        self.samples.clear();
        self.old_path = Some(self.sent);
        self.last_report = None;
        self.packets_per_frame = 1.0;
        self.rate.path_changed();
        if lost {
            self.pending.clear();
            self.pending_bytes = 0;
            self.acked = self.sent;
        }
    }

    pub fn snapshot(&self, now: Instant) -> FlowSnapshot {
        let loss_estimate_pct = self
            .rate
            .loss
            .filter(|(_, at)| now < *at + LOSS_TTL)
            .map(|(l, _)| l * 100.0);
        let (last_report_frames, last_report_stalled) =
            self.last_report.map_or((0, 0), |(_, r)| (r.frames, r.stalled));
        FlowSnapshot {
            target_kbps: self.rate.target,
            applied_kbps: self.bitrate_kbps(),
            adaptive: self.adaptive,
            estimated_capacity_kbps: self.rate.capacity,
            srtt_ms: self.srtt_ms,
            min_rtt_ms: self.min_rtt.get().unwrap_or(0.0),
            queue_delay_ms: self.queue_delay(),
            inflight_frames: self.pending.len() as u32,
            inflight_bytes: self.pending_bytes,
            window_bytes: self.window_bytes(),
            ack_stalled: self.ack_stalled(),
            recovering: self.refs.recovering(),
            last_report_frames,
            last_report_stalled,
            loss_estimate_pct,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct FlowSnapshot {
    pub target_kbps: u32,
    pub applied_kbps: u32,
    pub adaptive: bool,
    pub estimated_capacity_kbps: Option<f64>,
    pub srtt_ms: f64,
    pub min_rtt_ms: f64,
    pub queue_delay_ms: Option<f64>,
    pub inflight_frames: u32,
    pub inflight_bytes: usize,
    pub window_bytes: usize,
    pub ack_stalled: bool,
    pub recovering: bool,
    pub last_report_frames: u32,
    pub last_report_stalled: u32,
    pub loss_estimate_pct: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
struct Signals {
    standing: f64,
    busy: Option<f64>,
    used: Option<f64>,
    srtt: f64,
    blocked: bool,
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Keep,
    Rebase,
}

#[derive(Debug)]
struct Rate {
    target: u32,
    estimate: f64,
    applied: u32,
    raised: Option<Instant>,
    hold: Option<Instant>,
    episode: Option<(u32, f64)>,
    capacity: Option<f64>,
    loss: Option<(f64, Instant)>,
    loss_cut: Option<Instant>,
}

impl Rate {
    fn new(target: u32) -> Self {
        Self {
            target,
            estimate: target as f64,
            applied: target,
            raised: None,
            hold: None,
            episode: None,
            capacity: None,
            loss: None,
            loss_cut: None,
        }
    }

    fn on_loss(&mut self, loss: f64, now: Instant) {
        self.loss = Some((loss, now));
        if loss <= LOSS_HIGH || self.loss_cut.is_some_and(|t| now < t + LOSS_CUT_EVERY) {
            return;
        }
        self.loss_cut = Some(now);
        self.raised = None;
        self.estimate = (self.estimate * (1.0 - loss.min(1.0) / 2.0)).max(self.floor());
        self.apply();
    }

    fn path_changed(&mut self) {
        self.capacity = None;
        self.episode = None;
        self.hold = None;
        self.loss = None;
        self.loss_cut = None;
        self.raised = None;
    }

    fn lossy(&self, now: Instant) -> bool {
        self.loss
            .is_some_and(|(l, at)| l > LOSS_LOW && now < at + LOSS_TTL)
    }

    fn floor(&self) -> f64 {
        (self.target / 6).max(300).min(self.target) as f64
    }

    fn update(&mut self, now: Instant, s: Signals) -> Verdict {
        if !s.srtt.is_finite() || !s.standing.is_finite() {
            return Verdict::Keep;
        }
        let held = self.hold.is_some_and(|t| now < t);
        let wait = Duration::from_secs_f64(((s.srtt + s.standing) / 1000.0).clamp(0.1, 1.0));
        if s.standing > QUEUE_HIGH_MS || (s.blocked && s.standing > QUEUE_LOW_MS) {
            self.raised = None;
            if held {
                return Verdict::Keep;
            }
            match self.episode {
                Some((times, last)) if s.standing < last * 0.8 => {
                    self.episode = Some((times, s.standing));
                    self.hold = Some(now + wait);
                    return Verdict::Keep;
                }
                Some((times, last)) if times >= 2 && s.standing <= last * 1.1 => {
                    self.episode = None;
                    self.hold = None;
                    return Verdict::Rebase;
                }
                _ => {}
            }
            let next = match s.busy {
                Some(busy) => (busy * 0.85).min(self.estimate * 0.9),
                None => self.estimate * 0.8,
            };
            self.estimate = next.max(self.floor());
            if s.busy.is_some() {
                self.capacity = s.busy;
            }
            let times = self.episode.map_or(0, |(t, _)| t);
            self.episode = Some((times + 1, s.standing));
            self.hold = Some(now + wait);
        } else if s.standing < QUEUE_LOW_MS {
            self.episode = None;
            if held {
                self.raised = None;
                return Verdict::Keep;
            }
            let dt = self.raised.map_or(0.0, |t| {
                now.saturating_duration_since(t).as_secs_f64().min(0.2)
            });
            self.raised = Some(now);
            if s.used.is_some_and(|u| u >= self.estimate * 0.5) && !self.lossy(now) {
                let near = self.capacity.is_some_and(|c| self.estimate >= c * 0.9);
                let per_sec = if near { 0.04 } else { 0.15 };
                self.estimate =
                    (self.estimate * (1.0 + per_sec * dt) + 100.0 * dt).min(self.target as f64);
                if self.capacity.is_some_and(|c| self.estimate > c * 1.2) {
                    self.capacity = None;
                }
            }
        } else {
            self.raised = None;
        }
        self.apply();
        Verdict::Keep
    }

    fn apply(&mut self) {
        let e = self.estimate.round() as u32;
        if e < self.applied || e >= self.applied + self.applied / 20 || e == self.target {
            self.applied = e;
        }
    }
}

#[derive(Default)]
pub struct Flow {
    state: Mutex<FlowState>,
    cv: Condvar,
    recovery: Mutex<Option<std::task::Waker>>,
}

impl Flow {
    pub fn sent(&self, bytes: usize) -> u32 {
        let mut state = self.state.lock().unwrap();
        let seq = state.sent.wrapping_add(1);
        state.on_sent(seq, bytes);
        seq
    }
    pub fn plan(&self, slots: u8) -> Plan {
        self.state.lock().unwrap().refs.plan(slots, Instant::now())
    }

    pub fn recovering(&self) -> bool {
        self.state.lock().unwrap().refs.recovering()
    }

    pub fn sent_frame(
        &self,
        bytes: usize,
        key: bool,
        plan: Plan,
        report: Option<LtrReport>,
    ) -> (u32, Option<u32>) {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap();
        let seq = state.sent.wrapping_add(1);
        state.on_sent_at(seq, bytes, now);
        let reference = state.refs.encoded(seq, key, plan, report, now);
        (seq, reference)
    }

    pub fn set_recovery_waker(&self, wake: std::task::Waker) {
        *self.recovery.lock().unwrap() = Some(wake);
    }

    pub fn lost(&self, decoded: u32) -> bool {
        self.lost_at(decoded, Instant::now())
    }

    fn lost_at(&self, decoded: u32, now: Instant) -> bool {
        let abandoned = self.state.lock().unwrap().lost(decoded, now);
        self.cv.notify_all();
        if abandoned {
            let wake = self.recovery.lock().unwrap().clone();
            if let Some(wake) = wake {
                wake.wake();
            }
        }
        abandoned
    }

    pub fn discard(&self, seq: u32) {
        let mut state = self.state.lock().unwrap();
        if let Some(index) = state.pending.iter().position(|f| f.seq == seq) {
            let f = state.pending.remove(index).unwrap();
            state.pending_bytes -= f.bytes;
            state.total = state.total.saturating_sub(f.bytes as u64);
        }
        drop(state);
        self.cv.notify_all();
    }
    pub fn ack(&self, seq: u32, arrived: Option<u64>) {
        self.state.lock().unwrap().on_ack(seq, arrived);
        self.cv.notify_all();
    }
    pub fn wake(&self) {
        // 与 wait_until 的最后一次 stop 检查同步，避免遗漏取消通知。
        let _guard = self.state.lock().unwrap();
        self.cv.notify_all();
    }
    pub fn wait_window(&self, fps: u8, stop: &AtomicBool, timeout: Duration) -> bool {
        self.wait_until(stop, timeout, |s| s.can_send(s.frame_bytes(fps)))
    }
    pub fn wait_room(&self, bytes: usize, stop: &AtomicBool, timeout: Duration) -> bool {
        self.wait_until(stop, timeout, |s| s.can_send(bytes))
    }
    fn wait_until(
        &self,
        stop: &AtomicBool,
        timeout: Duration,
        ready: impl Fn(&FlowState) -> bool,
    ) -> bool {
        let mut state = self.state.lock().unwrap();
        if !ready(&state) {
            state.note_blocked();
        }
        let (state, _) = self
            .cv
            .wait_timeout_while(state, timeout, |s| {
                !ready(s) && !stop.load(Ordering::Acquire)
            })
            .unwrap();
        !stop.load(Ordering::Acquire) && ready(&state)
    }
    pub fn ack_stalled(&self) -> bool {
        self.state.lock().unwrap().ack_stalled()
    }
    /// Stop the old encoder before taking this boundary, then start the new one.
    pub fn next_seq(&self) -> u32 {
        self.state.lock().unwrap().sent.wrapping_add(1)
    }
    pub fn stopped(&self) {
        self.recovery.lock().unwrap().take();
        self.state.lock().unwrap().stopped();
        self.cv.notify_all();
    }

    pub fn path_changed(&self, lost: bool) {
        self.state.lock().unwrap().path_changed(lost);
        self.cv.notify_all();
    }
    pub fn set_target(&self, kbps: u32, adaptive: bool) {
        self.state.lock().unwrap().set_target(kbps, adaptive);
        self.cv.notify_all();
    }
    pub fn bitrate_kbps(&self) -> u32 {
        self.state.lock().unwrap().bitrate_kbps()
    }

    pub fn feedback(&self, report: VideoReport) {
        self.state.lock().unwrap().feedback(report, Instant::now());
        self.cv.notify_all();
    }

    pub fn snapshot(&self) -> FlowSnapshot {
        self.state.lock().unwrap().snapshot(Instant::now())
    }

    #[cfg(test)]
    pub(crate) fn inflight_for_test(&self) -> u32 {
        self.state.lock().unwrap().inflight()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_stream_forgets_its_frames_in_flight() {
        let mut f = FlowState::default();
        f.on_sent(1, 100);
        f.on_sent(2, 100);
        f.stopped();
        assert_eq!(f.inflight(), 0);
        assert!(!f.ack_stalled());
        f.on_ack(2, None);
        assert_eq!(f.inflight(), 0);
        f.on_sent(3, 100);
        assert_eq!(f.inflight(), 1);
        f.on_ack(3, None);
        assert_eq!(f.inflight(), 0);
    }

    #[test]
    fn rejects_future_and_stale_ack_and_counts_only_sent_frames() {
        let mut f = FlowState::default();
        f.on_ack(100, None);
        assert_eq!(f.inflight(), 0);
        f.on_sent(1, 100);
        f.on_ack(100, None);
        assert_eq!(f.inflight(), 1);
        f.on_ack(1, None);
        f.on_sent(1000, 100);
        assert_eq!(f.inflight(), 1);
        f.on_ack(1, None);
        assert_eq!(f.inflight(), 1);
        f.on_ack(1000, None);
        assert_eq!(f.inflight(), 0);
    }

    #[test]
    fn sequence_survives_pipeline_replacement_and_wraps() {
        let f = Flow::default();
        assert_eq!(f.sent(100), 1);
        assert_eq!(f.sent(100), 2);
        f.ack(1, None);
        assert!(f.wait_window(60, &AtomicBool::new(false), Duration::ZERO));
        let mut state = FlowState::default();
        state.on_sent(u32::MAX, 100);
        state.on_sent(0, 100);
        state.on_ack(0, None);
        assert_eq!(state.inflight(), 0);
    }

    #[test]
    fn a_lost_path_frees_the_window() {
        let f = Flow::default();
        let stop = AtomicBool::new(false);
        let window = f.state.lock().unwrap().window_bytes();
        let lost = f.sent(window);
        assert!(!f.wait_room(1, &stop, Duration::ZERO));
        f.path_changed(false);
        assert!(!f.wait_room(1, &stop, Duration::ZERO));
        f.path_changed(true);
        assert!(f.wait_room(window, &stop, Duration::ZERO));
        let next = f.sent(100);
        f.ack(lost, Some(1));
        assert_eq!(f.state.lock().unwrap().inflight(), 1);
        f.ack(next, Some(2));
        assert_eq!(f.state.lock().unwrap().inflight(), 0);
        {
            let s = f.state.lock().unwrap();
            assert!(s.min_owd.get().is_some() && s.min_rtt.get().is_some());
        }
        let old = f.sent(100);
        f.path_changed(false);
        {
            let s = f.state.lock().unwrap();
            assert!(s.min_owd.get().is_none() && s.min_rtt.get().is_none());
        }
        let new = f.sent(100);
        f.ack(old, Some(10_000));
        assert!(f.state.lock().unwrap().min_owd.get().is_none());
        assert_eq!(f.state.lock().unwrap().inflight(), 1);
        f.ack(new, Some(90_000));
        let s = f.state.lock().unwrap();
        assert!(s.min_owd.get().is_some() && s.min_rtt.get().is_some());
        assert_eq!(s.queue_delay(), Some(0.0));
    }

    #[test]
    fn lost_frames_free_the_window() {
        use std::sync::Arc;
        #[derive(Default)]
        struct Signal(AtomicBool);
        impl std::task::Wake for Signal {
            fn wake(self: Arc<Self>) {
                self.0.store(true, Ordering::Release);
            }
        }
        let f = Flow::default();
        let signal = Arc::new(Signal::default());
        f.set_recovery_waker(signal.clone().into());
        let stop = AtomicBool::new(false);
        let window = f.state.lock().unwrap().window_bytes();
        let mut seqs = Vec::new();
        for _ in 0..4 {
            let plan = f.plan(0);
            seqs.push(f.sent_frame(window / 4, false, plan, None).0);
        }
        assert!(!f.wait_room(window / 4, &stop, Duration::ZERO));
        f.ack(seqs[0], Some(1));
        // 控制端解到了第 2 帧（它的确认还在路上），之后的等不到了。编码器不能控制长期参考帧，只能编关键帧：
        // 第一次报告先不管（重传多半还在路上），在途的帧照样等着
        assert!(!f.lost(seqs[1]));
        assert!(!f.recovering());
        assert!(!signal.0.load(Ordering::Acquire));
        assert_eq!(f.state.lock().unwrap().inflight(), 3);
        // 控制端重报了：第 3、4 帧作废
        let again = Instant::now() + crate::refs::KEY_REPEAT_MIN;
        assert!(f.lost_at(seqs[1], again));
        assert!(signal.0.load(Ordering::Acquire));
        assert_eq!(f.state.lock().unwrap().inflight(), 1);
        assert_eq!(f.state.lock().unwrap().pending_bytes, window / 4);
        assert!(f.recovering());
        assert!(f.plan(0).key);
        let (key, reference) = f.sent_frame(100, true, f.plan(0), None);
        assert_eq!(reference, None);
        assert!(!f.recovering());
        assert!(!f.lost(seqs[1]));
        assert_eq!(f.state.lock().unwrap().inflight(), 2);
        f.ack(seqs[3], Some(2));
        assert_eq!(f.state.lock().unwrap().inflight(), 1);
        f.ack(key, Some(3));
        assert_eq!(f.state.lock().unwrap().inflight(), 0);
        assert_eq!(f.sent_frame(100, false, f.plan(0), None).1, Some(key));
    }

    #[test]
    fn heavy_loss_cuts_and_moderate_loss_holds_the_bitrate() {
        let mut r = Rate::new(10_000);
        let t0 = Instant::now();
        r.on_loss(0.2, t0);
        assert_eq!(r.applied, 9_000);
        r.on_loss(0.2, t0 + LOSS_CUT_EVERY / 2);
        assert_eq!(r.applied, 9_000);
        r.on_loss(0.2, t0 + LOSS_CUT_EVERY);
        assert_eq!(r.applied, 8_100);
        for i in 2..40 {
            r.on_loss(1.0, t0 + LOSS_CUT_EVERY * i);
        }
        assert_eq!(r.estimate, r.floor());

        let mut r = Rate::new(10_000);
        r.on_loss(0.2, t0);
        let calm = |used| Signals {
            standing: 0.0,
            busy: None,
            used: Some(used),
            srtt: 50.0,
            blocked: false,
        };
        let grows = |r: &mut Rate, at: Instant| {
            let before = r.estimate;
            r.update(at, calm(r.estimate));
            r.update(at + Duration::from_millis(100), calm(r.estimate));
            r.raised = None;
            r.estimate > before
        };
        let t1 = t0 + LOSS_CUT_EVERY * 2;
        r.on_loss(0.05, t1);
        assert_eq!(r.applied, 9_000);
        assert!(!grows(&mut r, t1));
        r.on_loss(0.01, t1 + Duration::from_secs(1));
        assert!(grows(&mut r, t1 + Duration::from_secs(1)));
        r.on_loss(0.05, t1 + Duration::from_secs(2));
        assert!(!grows(&mut r, t1 + Duration::from_secs(2)));
        assert!(grows(&mut r, t1 + Duration::from_secs(2) + LOSS_TTL));
    }

    #[test]
    fn stream_reports_need_enough_recent_frames() {
        let mut f = FlowState::default();
        let now = Instant::now();
        let r = VideoReport {
            frames: 10,
            stalled: 5,
        };
        let target = f.bitrate_kbps();
        f.feedback(r, now);
        f.feedback(r, now + Duration::from_secs(3));
        assert_eq!(f.bitrate_kbps(), target);
        f.feedback(r, now + Duration::from_millis(3500));
        assert_eq!(f.bitrate_kbps(), target * 3 / 4);
    }

    #[test]
    fn missing_video_ack_expires_even_when_control_still_works() {
        let mut flow = FlowState::default();
        flow.on_sent(1, 100);
        flow.pending.front_mut().unwrap().at =
            Instant::now() - ACK_TIMEOUT - Duration::from_secs(1);
        assert!(flow.ack_stalled());
        flow.on_ack(1, None);
        assert!(!flow.ack_stalled());
    }

    #[test]
    fn the_window_is_bytes_at_the_current_rate() {
        let mut f = FlowState::default();
        f.set_target(4000, true);
        assert_eq!(f.window_bytes(), 75_000);
        f.min_rtt.push(30.0, Instant::now());
        assert_eq!(f.window_bytes(), 40_000);
        assert!(f.can_send(10 * 1024 * 1024));
        f.on_sent(1, 30_000);
        assert!(f.can_send(10_000));
        assert!(!f.can_send(10_001));
        f.on_ack(1, None);
        assert!(f.can_send(10 * 1024 * 1024));
        f.set_target(100, true);
        assert_eq!(f.window_bytes(), MIN_WINDOW_BYTES);
        f.set_target(100_000, true);
        f.min_rtt.push(5_000.0, Instant::now() + MIN_RTT_WINDOW * 2);
        assert_eq!(f.window_bytes(), MAX_INFLIGHT_BYTES);
        f.set_target(4000, true);
        let mut f2 = FlowState::default();
        for seq in 1..=MAX_WINDOW {
            assert!(f2.can_send(1));
            f2.on_sent(seq, 1);
        }
        assert!(!f2.can_send(1));
    }

    #[test]
    fn byte_budget_is_released_by_ack_and_cancelled_frames() {
        let f = Flow::default();
        let stop = AtomicBool::new(false);
        let window = f.state.lock().unwrap().window_bytes();
        let seq = f.sent(window - 100);
        assert!(f.wait_room(100, &stop, Duration::ZERO));
        assert!(!f.wait_room(101, &stop, Duration::ZERO));
        f.ack(seq, None);
        assert!(f.wait_room(MAX_INFLIGHT_BYTES * 2, &stop, Duration::ZERO));
        let seq = f.sent(window);
        assert!(!f.wait_window(60, &stop, Duration::ZERO));
        f.discard(seq);
        assert!(f.wait_window(60, &stop, Duration::ZERO));
        assert_eq!(f.state.lock().unwrap().total, (window - 100) as u64);
    }

    #[test]
    fn stopped_pipeline_cannot_emit_another_frame() {
        assert!(!Flow::default().wait_window(30, &AtomicBool::new(true), Duration::ZERO));
    }

    #[test]
    fn min_rtt_is_a_sliding_window_minimum() {
        let mut f = FlowState::default();
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        f.min_rtt.push(50.0, at(0));
        f.min_rtt.push(120.0, at(1));
        f.min_rtt.push(80.0, at(2));
        assert_eq!(f.rtt().1, 50.0);
        f.min_rtt.push(200.0, at(11));
        assert_eq!(f.rtt().1, 80.0);
        f.min_rtt.push(300.0, at(13));
        assert_eq!(f.rtt().1, 200.0);
        f.min_rtt.push(250.0, at(100));
        assert_eq!(f.rtt().1, 250.0);
    }

    #[test]
    fn queue_delay_is_relative_to_the_fastest_frame() {
        let mut f = FlowState::default();
        assert_eq!(f.queue_delay(), None);
        let skew = 3_600_000_000u64;
        let sent = |f: &mut FlowState, seq: u32, at_ms: u64| {
            f.on_sent(seq, 100);
            f.pending.back_mut().unwrap().at = f.epoch + Duration::from_millis(at_ms);
        };
        sent(&mut f, 1, 0);
        f.on_ack(1, Some(skew + 20_000));
        assert_eq!(f.queue_delay(), Some(0.0));
        sent(&mut f, 2, 100);
        f.on_ack(2, Some(skew + 170_000));
        assert!((f.queue_delay().unwrap() - 50.0).abs() < 1e-6);
        sent(&mut f, 3, 200);
        f.on_ack(3, None);
        assert!((f.queue_delay().unwrap() - 50.0).abs() < 1e-6);
    }

    struct Link {
        kbps: f64,
        prop_ms: f64,
        free: f64,
    }

    impl Link {
        fn new(kbps: f64, prop_ms: f64) -> Self {
            Self {
                kbps,
                prop_ms,
                free: 0.0,
            }
        }

        fn send(&mut self, at: f64, bytes: usize) -> (f64, f64) {
            let start = at.max(self.free);
            self.free = start + bytes as f64 * 8.0 / self.kbps;
            (start + self.prop_ms, self.free + 2.0 * self.prop_ms)
        }
    }

    struct Sim {
        f: FlowState,
        link: Link,
        t0: Instant,
        now: f64,
        seq: u32,
        acks: VecDeque<(f64, u32, u64)>,
        queues: VecDeque<(f64, f64)>,
        fps: u8,
    }

    impl Sim {
        fn new(target: u32, link: Link) -> Self {
            let mut f = FlowState::default();
            f.set_target(target, true);
            let t0 = f.epoch;
            Self {
                f,
                link,
                t0,
                now: 0.0,
                seq: 0,
                acks: VecDeque::new(),
                queues: VecDeque::new(),
                fps: 60,
            }
        }

        fn at(&self, ms: f64) -> Instant {
            self.t0 + Duration::from_secs_f64(ms / 1000.0)
        }

        fn run(&mut self, secs: f64) {
            let frame = 1000.0 / self.fps as f64;
            let end = self.now + secs * 1000.0;
            while self.now < end {
                while let Some(&(t, seq, arrived)) = self.acks.front() {
                    if t > self.now {
                        break;
                    }
                    self.acks.pop_front();
                    self.f.on_ack_at(seq, Some(arrived), self.at(t));
                }
                let bytes = frame_bytes(self.f.bitrate_kbps(), self.fps);
                if !self.f.can_send(bytes) {
                    self.f.note_blocked();
                } else {
                    self.seq += 1;
                    self.f.on_sent_at(self.seq, bytes, self.at(self.now));
                    let (first, ack) = self.link.send(self.now, bytes);
                    let arrived = ((first + 5000.0) * 1000.0) as u64;
                    self.acks.push_back((ack, self.seq, arrived));
                    self.queues
                        .push_back((self.now, first - self.link.prop_ms - self.now));
                }
                self.now += frame;
                while self
                    .queues
                    .front()
                    .is_some_and(|&(t, _)| t < self.now - 1000.0)
                {
                    self.queues.pop_front();
                }
            }
        }

        fn worst_queue(&self) -> f64 {
            self.queues.iter().map(|&(_, q)| q).fold(0.0, f64::max)
        }
    }

    #[test]
    fn startup_window_tracks_paced_sends_only_until_the_first_ack() {
        let mut s = Sim::new(8000, Link::new(50_000.0, 110.0));
        s.run(0.225);
        assert_eq!((s.seq, s.f.inflight()), (14, 14));
        s.run(0.1);
        assert!(s.f.rtt().1 > 220.0);
        assert_eq!(s.f.bitrate_kbps(), 8000);
        assert!(s.worst_queue() < 1.0);

        let mut desktop = Sim::new(4000, Link::new(50_000.0, 110.0));
        desktop.f.on_sent_at(1, 28_448, desktop.t0);
        assert_eq!(desktop.f.window_bytes(), 75_000);
        for seq in 2..=12 {
            assert!(desktop.f.can_send(frame_bytes(4000, 60)));
            desktop.f.on_sent_at(
                seq,
                frame_bytes(4000, 60),
                desktop.at((seq - 1) as f64 * 1000.0 / 60.0),
            );
        }
        assert!(!desktop.f.can_send(frame_bytes(4000, 60)));

        let mut slow = Sim::new(8000, Link::new(2000.0, 110.0));
        slow.run(0.28);
        assert_eq!(slow.f.window_bytes(), 250_000);
        assert!(!slow.f.can_send(frame_bytes(8000, 60)));
        slow.run(0.25);
        assert!(slow.f.bitrate_kbps() <= 2000);
    }

    #[test]
    fn startup_ignores_the_old_route_across_sequence_wrap() {
        let mut f = FlowState::default();
        let epoch = f.epoch;
        let at = |ms| epoch + Duration::from_millis(ms);
        f.on_sent_at(u32::MAX - 1, 500, at(0));
        f.on_sent_at(u32::MAX, 500, at(200));
        assert_eq!(f.window_bytes(), 125_000);
        f.path_changed(false);
        f.on_sent_at(0, 500, at(210));
        assert_eq!(f.window_bytes(), 75_000);
        f.on_ack_at(u32::MAX, None, at(215));
        assert_eq!(f.window_bytes(), 75_000);
        f.on_ack_at(0, None, at(230));
        assert_eq!(f.window_bytes(), 35_000);
    }

    #[test]
    fn a_clear_path_keeps_the_target() {
        let mut s = Sim::new(8000, Link::new(50_000.0, 20.0));
        s.run(10.0);
        assert_eq!(s.f.bitrate_kbps(), 8000);
        assert!(s.worst_queue() < 1.0, "{}", s.worst_queue());
    }

    #[test]
    fn follows_a_bandwidth_drop_quickly() {
        let mut s = Sim::new(8000, Link::new(50_000.0, 20.0));
        s.run(3.0);
        s.link.kbps = 3000.0;
        s.run(0.5);
        let kbps = s.f.bitrate_kbps();
        assert!(kbps <= 3000, "{kbps}");
        s.run(10.0);
        let kbps = s.f.bitrate_kbps();
        assert!((2000..=3400).contains(&kbps), "{kbps}");
        assert!(s.worst_queue() < 80.0, "{}", s.worst_queue());
        s.link.kbps = 50_000.0;
        s.run(15.0);
        assert_eq!(s.f.bitrate_kbps(), 8000);
    }

    #[test]
    fn starts_too_high() {
        let mut s = Sim::new(8000, Link::new(2000.0, 40.0));
        s.run(2.0);
        let kbps = s.f.bitrate_kbps();
        assert!(kbps <= 2000, "{kbps}");
        s.run(10.0);
        assert!(s.worst_queue() < 100.0, "{}", s.worst_queue());
    }

    #[test]
    fn a_slower_route_is_not_congestion() {
        let mut s = Sim::new(4000, Link::new(50_000.0, 20.0));
        s.run(3.0);
        s.link.prop_ms = 60.0;
        let mut low = u32::MAX;
        for _ in 0..30 {
            s.run(0.1);
            low = low.min(s.f.bitrate_kbps());
        }
        assert!((2800..4000).contains(&low), "{low}");
        s.run(10.0);
        assert_eq!(s.f.bitrate_kbps(), 4000);
        assert!(s.worst_queue() < 1.0, "{}", s.worst_queue());
    }

    #[test]
    fn a_single_slow_frame_is_not_congestion() {
        let mut r = Rate::new(4000);
        let now = Instant::now();
        let s = |standing| Signals {
            standing,
            busy: None,
            used: Some(4000.0),
            srtt: 50.0,
            blocked: false,
        };
        r.update(now, s(QUEUE_HIGH_MS));
        assert_eq!(r.applied, 4000);
        r.update(now, s(QUEUE_HIGH_MS + 1.0));
        assert_eq!(r.applied, 3200);
    }

    #[test]
    fn window_limited_while_queueing_is_congestion() {
        let now = Instant::now();
        let s = |standing, blocked| Signals {
            standing,
            busy: Some(3000.0),
            used: Some(4000.0),
            srtt: 50.0,
            blocked,
        };
        let mut r = Rate::new(4000);
        r.update(now, s(QUEUE_LOW_MS - 1.0, true));
        r.update(now, s(QUEUE_HIGH_MS - 1.0, false));
        assert_eq!(r.applied, 4000);
        r.update(now, s(QUEUE_LOW_MS + 1.0, true));
        assert_eq!(r.applied, 2550);
    }

    #[test]
    fn no_raise_without_evidence() {
        let mut r = Rate::new(4000);
        r.estimate = 1000.0;
        r.applied = 1000;
        let t0 = Instant::now();
        let idle = Signals {
            standing: 0.0,
            busy: None,
            used: Some(100.0),
            srtt: 50.0,
            blocked: false,
        };
        for i in 0..100 {
            r.update(t0 + Duration::from_millis(i * 100), idle);
        }
        assert_eq!(r.applied, 1000);
        for i in 100..200 {
            let busy = Signals {
                used: Some(r.estimate),
                ..idle
            };
            r.update(t0 + Duration::from_millis(i * 100), busy);
        }
        assert!(r.applied > 2500, "{}", r.applied);
    }

    #[test]
    fn fixed_bitrate() {
        let mut s = Sim::new(8000, Link::new(2000.0, 20.0));
        s.f.set_target(8000, false);
        s.run(5.0);
        assert_eq!(s.f.bitrate_kbps(), 8000);
        assert!(s.worst_queue() < 70.0, "{}", s.worst_queue());
        s.f.set_target(8000, true);
        assert!(s.f.bitrate_kbps() < 3000, "{}", s.f.bitrate_kbps());
        s.f.set_target(1000, true);
        assert_eq!(s.f.bitrate_kbps(), 1000);
    }

    #[test]
    fn small_changes_are_not_applied() {
        let mut r = Rate::new(4000);
        r.estimate = 2000.0;
        r.applied = 2000;
        r.estimate = 2090.0;
        r.apply();
        assert_eq!(r.applied, 2000);
        r.estimate = 2100.0;
        r.apply();
        assert_eq!(r.applied, 2100);
        r.estimate = 2099.0;
        r.apply();
        assert_eq!(r.applied, 2099);
    }

    #[test]
    fn discard_keeps_throughput_samples_monotonic() {
        let mut s = FlowState::default();
        let t0 = s.epoch;
        s.on_sent_at(1, 10_000, t0);
        s.on_sent_at(2, 50_000, t0 + Duration::from_millis(20));
        // Discard frame 2, then send frame 3 with smaller size so stale `total` would have gone backwards.
        if let Some(idx) = s.pending.iter().position(|f| f.seq == 2) {
            let f = s.pending.remove(idx).unwrap();
            s.pending_bytes -= f.bytes;
            s.total = s.total.saturating_sub(f.bytes as u64);
        }
        s.on_sent_at(3, 1_000, t0 + Duration::from_millis(120));
        s.on_ack_at(1, Some(10_000), t0 + Duration::from_millis(30));
        s.on_ack_at(3, Some(130_000), t0 + Duration::from_millis(150));
        let used = s.used_kbps().unwrap();
        assert!(used.is_finite() && used > 0.0 && used < 10_000.0, "{used}");
    }

    #[test]
    fn path_changed_clears_stale_capacity_loss_and_episode_state() {
        let mut f = FlowState::default();
        let t0 = Instant::now();
        f.rate.capacity = Some(650.0);
        f.rate.episode = Some((2, 120.0));
        f.rate.hold = Some(t0 + Duration::from_secs(5));
        f.rate.loss = Some((0.25, t0));
        f.rate.loss_cut = Some(t0);
        f.rate.raised = Some(t0);

        f.path_changed(false);
        assert!(f.rate.capacity.is_none());
        assert!(f.rate.episode.is_none());
        assert!(f.rate.hold.is_none());
        assert!(f.rate.loss.is_none());
        assert!(f.rate.loss_cut.is_none());
        assert!(f.rate.raised.is_none());
    }
}
