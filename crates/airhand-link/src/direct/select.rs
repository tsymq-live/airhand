use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;

use super::Via;
use crate::paths::PathKind;

pub const PROBE_EVERY: Duration = Duration::from_millis(250);
pub const SAMPLES: usize = 40;
const MIN_SAMPLES: usize = 3;
pub const PREFER_DIRECT_MS: f64 = 2.0;
const QUEUE_TOLERANCE_MS: f64 = 40.0;
const QUEUE_WEIGHT: f64 = 1.25;
const EWMA_ALPHA: f64 = 0.25;
const LOSS_FREE_THRESHOLD: f64 = 0.01;
const LOSS_PENALTY_SCALE: f64 = 1500.0;
const PROBE_WINDOW: usize = 20;
const MIN_LOSS_SAMPLES: usize = 6;
pub const SWITCH_AFTER: Duration = Duration::from_secs(2);
pub const SWITCH_BACK_AFTER: Duration = Duration::from_secs(3);
pub const HOLD_AFTER_LOSS: Duration = Duration::from_secs(5);
const HOLD_AFTER_CONGESTION: Duration = Duration::from_secs(8);

fn loss_penalty(rate: f64) -> f64 {
    (rate - LOSS_FREE_THRESHOLD).max(0.0) * LOSS_PENALTY_SCALE
}

// Before application probes are available, compare QUIC handshakes on the same scale.
pub(super) fn connection_score(conn: &quinn::Connection) -> f64 {
    let path = conn.stats().path;
    let loss = if path.sent_packets >= MIN_LOSS_SAMPLES as u64 {
        path.lost_packets as f64 / path.sent_packets as f64
    } else {
        0.0
    };
    (path.rtt.as_secs_f64() * 1000.0).max(0.1) + loss_penalty(loss)
}

pub fn dead_after(rtt_ms: Option<f64>) -> Duration {
    let secs = rtt_ms
        .filter(|r| r.is_finite() && *r >= 0.0)
        .map_or(0.0, |r| (r / 1000.0).clamp(0.0, 60.0));
    let rtt = Duration::from_secs_f64(secs);
    (rtt * 4).max(Duration::from_secs(1))
}

pub fn back_margin(relay_ms: f64) -> f64 {
    if !relay_ms.is_finite() || relay_ms < 0.0 {
        return 5.0;
    }
    (relay_ms * 0.1).max(5.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Switch {
    pub to: Via,
    pub lost: bool,
}

#[derive(Default)]
struct Path {
    rtts: VecDeque<f64>,
    ewma_rtt: Option<f64>,
    last: Option<Instant>,
    kind: PathKind,
    present: bool,
    hold_until: Option<Instant>,
    pending_probes: VecDeque<(u64, Instant)>,
    probe_outcomes: VecDeque<bool>,
}

impl Path {
    fn for_relay() -> Self {
        Self {
            present: true,
            ..Default::default()
        }
    }

    fn push_outcome(&mut self, ok: bool) {
        if self.probe_outcomes.len() == PROBE_WINDOW {
            self.probe_outcomes.pop_front();
        }
        self.probe_outcomes.push_back(ok);
    }

    fn sample(&mut self, rtt_ms: f64, now: Instant) {
        if !rtt_ms.is_finite() || rtt_ms < 0.0 {
            return;
        }
        self.present = true;
        if self.rtts.len() == SAMPLES {
            self.rtts.pop_front();
        }
        self.rtts.push_back(rtt_ms);
        self.ewma_rtt = Some(match self.ewma_rtt {
            Some(prev) => prev * (1.0 - EWMA_ALPHA) + rtt_ms * EWMA_ALPHA,
            None => rtt_ms,
        });
        self.last = Some(now);
    }

    fn on_probe_sent(&mut self, probe_t: u64, now: Instant) {
        self.expire_probes(now);
        if self.pending_probes.len() >= PROBE_WINDOW {
            self.pending_probes.pop_front();
        }
        self.pending_probes.push_back((probe_t, now));
    }

    fn on_probe_echo(&mut self, probe_t: u64, rtt_ms: f64, now: Instant) {
        if let Some(pos) = self.pending_probes.iter().position(|&(t, _)| t == probe_t) {
            self.pending_probes.remove(pos);
            self.push_outcome(true);
        }
        self.sample(rtt_ms, now);
    }

    fn expire_probes(&mut self, now: Instant) {
        let base_ms = self.rtt().unwrap_or(200.0);
        let max_wait = Duration::from_secs_f64((base_ms * 2.5 / 1000.0).clamp(0.5, 2.0));
        while let Some(&(_, sent_at)) = self.pending_probes.front() {
            if now.saturating_duration_since(sent_at) <= max_wait {
                break;
            }
            self.pending_probes.pop_front();
            self.push_outcome(false);
        }
    }

    fn reset(&mut self) {
        self.rtts.clear();
        self.ewma_rtt = None;
        self.last = None;
        self.pending_probes.clear();
        self.probe_outcomes.clear();
    }

    fn rtt(&self) -> Option<f64> {
        if self.rtts.len() < MIN_SAMPLES {
            return None;
        }
        self.rtts.iter().copied().reduce(f64::min)
    }

    fn loss_rate(&self) -> f64 {
        if self.probe_outcomes.len() < MIN_LOSS_SAMPLES {
            return 0.0;
        }
        let lost = self.probe_outcomes.iter().filter(|&&ok| !ok).count();
        lost as f64 / self.probe_outcomes.len() as f64
    }

    fn raw_score(&self) -> Option<f64> {
        let min_r = self.rtt()?;
        let cur_r = self.ewma_rtt.unwrap_or(min_r);
        let queue_r = (cur_r - min_r).max(0.0);
        let excess_queue = (queue_r - QUEUE_TOLERANCE_MS).max(0.0);
        // Include moderate persistent queueing without switching on every transient burst.
        let queue = queue_r.min(QUEUE_TOLERANCE_MS) * 0.075 + excess_queue * QUEUE_WEIGHT;
        Some(min_r + queue + loss_penalty(self.loss_rate()))
    }

    fn alive(&self, now: Instant) -> bool {
        self.present
            && self
                .last
                .is_some_and(|t| now.saturating_duration_since(t) < dead_after(self.rtt()))
    }

    fn held(&self, now: Instant) -> bool {
        self.hold_until.is_some_and(|t| now < t)
    }
}

pub struct Selector {
    pub(super) prefer_direct: bool,
    relay: Path,
    direct: Path,
    alt: Path,
    media: Via,
    better_since: Option<(Via, Instant)>,
    used_direct: bool,
}

impl Default for Selector {
    fn default() -> Self {
        Self {
            prefer_direct: false,
            relay: Path::for_relay(),
            direct: Path::default(),
            alt: Path::default(),
            media: Via::Relay,
            better_since: None,
            used_direct: false,
        }
    }
}

impl Selector {
    pub fn media(&self) -> Via {
        self.media
    }

    pub fn rtt(&self, via: Via) -> Option<f64> {
        self.path(via).rtt()
    }

    pub fn ewma_rtt(&self, via: Via) -> Option<f64> {
        self.path(via).ewma_rtt
    }

    pub fn score_ms(&self, via: Via, now: Instant) -> Option<f64> {
        let p = self.path(via);
        if !p.alive(now) {
            return None;
        }
        p.raw_score()
    }

    pub fn set_path_kind(&mut self, via: Via, kind: PathKind) {
        self.path_mut(via).kind = kind;
    }

    pub fn set_present(&mut self, via: Via, present: bool) {
        let p = self.path_mut(via);
        p.present = present || via == Via::Relay;
        if !p.present {
            p.reset();
        }
    }

    pub fn reset_slot(&mut self, via: Via, kind: PathKind) {
        let p = self.path_mut(via);
        p.reset();
        p.hold_until = None;
        p.kind = kind;
        p.present = true;
        if self.better_since.is_some_and(|(v, _)| v == via) {
            self.better_since = None;
        }
    }

    fn path(&self, via: Via) -> &Path {
        match via {
            Via::Relay => &self.relay,
            Via::Direct => &self.direct,
            Via::DirectAlt => &self.alt,
        }
    }

    fn path_mut(&mut self, via: Via) -> &mut Path {
        match via {
            Via::Relay => &mut self.relay,
            Via::Direct => &mut self.direct,
            Via::DirectAlt => &mut self.alt,
        }
    }

    fn adjusted_score(&self, via: Via, now: Instant) -> Option<(f64, f64)> {
        let p = self.path(via);
        if !p.alive(now) {
            return None;
        }
        let raw = p.raw_score()?;
        let bonus = if via.is_direct() { PREFER_DIRECT_MS } else { 0.0 };
        // A bounded preference keeps loss and queue penalties effective.
        let preference = if self.prefer_direct && via.is_direct() { 40.0 } else { 0.0 };
        Some((raw - bonus - preference, raw))
    }

    pub fn sample(&mut self, via: Via, rtt_ms: f64, now: Instant) {
        self.path_mut(via).sample(rtt_ms, now);
    }

    pub fn on_probe_sent(&mut self, via: Via, probe_t: u64, now: Instant) {
        self.path_mut(via).on_probe_sent(probe_t, now);
    }

    pub fn on_probe_echo(&mut self, via: Via, probe_t: u64, rtt_ms: f64, now: Instant) {
        self.path_mut(via).on_probe_echo(probe_t, rtt_ms, now);
    }

    fn best_fallback(&self, exclude: Via, now: Instant) -> Via {
        let candidates = [Via::Direct, Via::DirectAlt, Via::Relay];
        candidates
            .into_iter()
            .filter(|&v| v != exclude)
            .filter_map(|v| {
                if v != Via::Relay && self.path(v).held(now) {
                    return None;
                }
                self.adjusted_score(v, now).map(|(adj, _)| (v, adj))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(v, _)| v)
            .unwrap_or(Via::Relay)
    }

    pub fn broken(&mut self, now: Instant) -> Switch {
        let old = self.media;
        if old.is_direct() {
            let p = self.path_mut(old);
            p.last = None;
            p.hold_until = Some(now + HOLD_AFTER_LOSS);
            let next = self.best_fallback(old, now);
            self.media = next;
            self.better_since = None;
            Switch {
                to: next,
                lost: true,
            }
        } else {
            self.direct.last = None;
            self.direct.hold_until = Some(now + HOLD_AFTER_LOSS);
            self.media = Via::Relay;
            self.better_since = None;
            Switch {
                to: Via::Relay,
                lost: true,
            }
        }
    }

    pub fn broken_via(&mut self, via: Via, now: Instant) -> Option<Switch> {
        if via == Via::Relay {
            return None;
        }
        let p = self.path_mut(via);
        p.reset();
        p.present = false;
        p.hold_until = Some(now + HOLD_AFTER_LOSS);
        if self.media != via {
            if self.better_since.is_some_and(|(v, _)| v == via) {
                self.better_since = None;
            }
            return None;
        }
        let next = self.best_fallback(via, now);
        self.media = next;
        self.better_since = None;
        Some(Switch {
            to: next,
            lost: true,
        })
    }

    pub fn decide(&mut self, now: Instant) -> Option<Switch> {
        self.relay.expire_probes(now);
        self.direct.expire_probes(now);
        self.alt.expire_probes(now);

        if self.media.is_direct() && !self.path(self.media).alive(now) {
            let old = self.media;
            self.path_mut(old).hold_until = Some(now + HOLD_AFTER_LOSS);
            let next = self.best_fallback(old, now);
            self.media = next;
            self.better_since = None;
            return Some(Switch {
                to: next,
                lost: true,
            });
        }

        // Fast initial promotion from Relay -> first qualifying Direct path when relay is silent or
        // slower (preserving immediate initial upgrade semantics before used_direct is set).
        if self.media == Via::Relay && !self.used_direct {
            let relay_alive = self.relay.alive(now);
            let relay_score = relay_alive.then(|| self.adjusted_score(Via::Relay, now)).flatten();
            let best_direct = [Via::Direct, Via::DirectAlt]
                .into_iter()
                .filter(|&v| !self.path(v).held(now))
                .filter_map(|v| {
                    let (adj, raw) = self.adjusted_score(v, now)?;
                    let ok = match relay_score {
                        Some((r_adj, _)) => adj <= r_adj,
                        None => true,
                    };
                    ok.then_some((v, adj, raw))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((to, _, _)) = best_direct {
                self.used_direct = true;
                self.media = to;
                self.better_since = None;
                return Some(Switch { to, lost: false });
            }
        }

        let cur_adj = self.adjusted_score(self.media, now).map(|(adj, _)| adj);
        let best = [Via::Direct, Via::DirectAlt, Via::Relay]
            .into_iter()
            .filter(|&v| v == Via::Relay || !self.path(v).held(now))
            .filter_map(|v| self.adjusted_score(v, now).map(|(adj, raw)| (v, adj, raw)))
            .min_by(|a, b| a.1.total_cmp(&b.1));

        let Some((best_via, best_adj, best_raw)) = best else {
            self.better_since = None;
            return None;
        };

        if best_via == self.media {
            self.better_since = None;
            return None;
        }

        if let Some(cur_adj) = cur_adj {
            let margin = if self.media == Via::Relay && best_via.is_direct() {
                0.0
            } else {
                back_margin(best_raw)
            };
            if best_adj + margin >= cur_adj {
                self.better_since = None;
                return None;
            }
        }

        let required_wait = if self.media == Via::Relay && best_via.is_direct() {
            if self.used_direct {
                SWITCH_AFTER
            } else {
                Duration::ZERO
            }
        } else {
            SWITCH_BACK_AFTER
        };

        let since = match self.better_since {
            Some((v, t)) if v == best_via => t,
            _ => {
                self.better_since = Some((best_via, now));
                now
            }
        };
        if now.saturating_duration_since(since) < required_wait {
            return None;
        }

        let old = self.media;
        let old_bloated_or_lossy = old.is_direct() && {
            let p = self.path(old);
            let q = p
                .rtt()
                .zip(p.ewma_rtt)
                .is_some_and(|(m, e)| e - m > QUEUE_TOLERANCE_MS);
            q || p.loss_rate() > LOSS_FREE_THRESHOLD
        };
        if old_bloated_or_lossy {
            self.path_mut(old).hold_until = Some(now + HOLD_AFTER_CONGESTION);
        }
        if best_via.is_direct() {
            self.used_direct = true;
        }
        self.media = best_via;
        self.better_since = None;
        Some(Switch {
            to: best_via,
            lost: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_quality_direct_paths_get_equal_scores() {
        let mut s = Selector::default();
        let now = Instant::now();
        s.set_path_kind(Via::Direct, PathKind::System);
        s.set_path_kind(Via::DirectAlt, PathKind::PhysicalBypass);
        for _ in 0..MIN_SAMPLES {
            s.sample(Via::Direct, 20.0, now);
            s.sample(Via::DirectAlt, 20.0, now);
        }
        let score = s.adjusted_score(Via::Direct, now).unwrap();
        assert_eq!(Some(score), s.adjusted_score(Via::DirectAlt, now));
    }

    #[test]
    fn automatic_mode_ranks_quality_before_interface_and_reacts_to_moderate_loss() {
        let mut s = Selector::default();
        s.set_path_kind(Via::Direct, PathKind::PhysicalBypass);
        s.set_path_kind(Via::DirectAlt, PathKind::System);
        let mut now = Instant::now();
        for t in 1..=60 {
            now += PROBE_EVERY;
            s.sample(Via::Relay, 596.0, now);
            s.sample(Via::Direct, 32.0, now);
            s.on_probe_sent(Via::DirectAlt, t, now);
            if t <= 20 || t % 20 != 1 {
                s.on_probe_echo(Via::DirectAlt, t, 15.0, now);
            }
            s.decide(now);
            if t == 20 {
                assert_eq!(s.media(), Via::DirectAlt);
            }
        }
        assert_eq!(s.media(), Via::Direct);
    }

    #[test]
    fn slow_cross_pair_loses_to_relay_then_new_fast_direct() {
        let mut s = Selector::default();
        let mut now = Instant::now();
        s.set_path_kind(Via::Direct, PathKind::PhysicalBypass);
        run(&mut s, &mut now, 8, Some(596.0), Some(1156.0));
        assert_eq!(s.media(), Via::Relay);
        for _ in 0..6 {
            now += PROBE_EVERY;
            s.sample(Via::DirectAlt, 15.0, now);
            s.sample(Via::Relay, 596.0, now);
            s.decide(now);
        }
        assert_eq!(s.media(), Via::DirectAlt);
    }

    fn run(
        s: &mut Selector,
        now: &mut Instant,
        ticks: usize,
        relay: Option<f64>,
        direct: Option<f64>,
    ) -> Vec<Switch> {
        let mut out = Vec::new();
        for _ in 0..ticks {
            *now += PROBE_EVERY;
            if let Some(r) = relay {
                s.sample(Via::Relay, r, *now);
            }
            if let Some(d) = direct {
                s.sample(Via::Direct, d, *now);
            }
            out.extend(s.decide(*now));
        }
        out
    }

    fn to(via: Via, lost: bool) -> Switch {
        Switch { to: via, lost }
    }

    #[test]
    fn a_faster_direct_path_is_used_as_soon_as_it_is_measured() {
        let mut s = Selector::default();
        let mut now = Instant::now();
        assert!(run(&mut s, &mut now, 2, Some(80.0), Some(20.0)).is_empty());
        assert_eq!(
            run(&mut s, &mut now, 1, Some(80.0), Some(20.0)),
            [to(Via::Direct, false)]
        );
        assert_eq!(s.media(), Via::Direct);
        let mut s = Selector::default();
        let switches = run(&mut s, &mut now, 4, Some(30.0), Some(31.5));
        assert_eq!(switches, [to(Via::Direct, false)]);
    }

    #[test]
    fn a_slower_direct_path_is_not_used() {
        let mut s = Selector::default();
        let mut now = Instant::now();
        assert!(run(&mut s, &mut now, 40, Some(30.0), Some(60.0)).is_empty());
        assert_eq!(s.media(), Via::Relay);
    }

    #[test]
    fn queueing_on_the_media_path_does_not_make_it_flap() {
        let mut s = Selector::default();
        let mut now = Instant::now();
        run(&mut s, &mut now, 3, Some(40.0), Some(25.0));
        assert_eq!(s.media(), Via::Direct);
        for _ in 0..20 {
            assert!(run(&mut s, &mut now, 9, Some(40.0), Some(55.0)).is_empty());
            assert!(run(&mut s, &mut now, 1, Some(40.0), Some(25.0)).is_empty());
        }
    }

    #[test]
    fn switches_back_only_when_the_relay_is_clearly_faster_for_a_while() {
        let mut s = Selector::default();
        let mut now = Instant::now();
        run(&mut s, &mut now, 3, Some(50.0), Some(20.0));
        assert_eq!(s.media(), Via::Direct);
        assert!(run(&mut s, &mut now, 60, Some(50.0), Some(54.0)).is_empty());
        let ticks = SAMPLES + (SWITCH_BACK_AFTER.as_millis() / PROBE_EVERY.as_millis()) as usize;
        let early = run(&mut s, &mut now, SAMPLES - 1, Some(50.0), Some(90.0));
        assert!(early.is_empty(), "{early:?}");
        let switches = run(&mut s, &mut now, ticks, Some(50.0), Some(90.0));
        assert_eq!(switches, [to(Via::Relay, false)]);
        let quick = run(&mut s, &mut now, 4, Some(50.0), Some(20.0));
        assert!(quick.is_empty(), "{quick:?}");
        let later = run(&mut s, &mut now, 12, Some(50.0), Some(20.0));
        assert_eq!(later, [to(Via::Direct, false)]);
    }

    #[test]
    fn a_dead_direct_path_fails_over_immediately() {
        let mut s = Selector::default();
        let mut now = Instant::now();
        run(&mut s, &mut now, 3, Some(50.0), Some(20.0));
        assert_eq!(s.media(), Via::Direct);
        let switches = run(&mut s, &mut now, 4, Some(50.0), None);
        assert_eq!(switches, [to(Via::Relay, true)]);
        let ticks = (HOLD_AFTER_LOSS.as_millis() / PROBE_EVERY.as_millis()) as usize;
        let held = run(&mut s, &mut now, ticks - 4, Some(50.0), Some(20.0));
        assert!(held.is_empty(), "{held:?}");
        let back = run(&mut s, &mut now, 20, Some(50.0), Some(20.0));
        assert_eq!(back, [to(Via::Direct, false)]);
        assert_eq!(s.broken(now), to(Via::Relay, true));
        assert_eq!(s.media(), Via::Relay);
        assert_eq!(s.broken(now), to(Via::Relay, true));
        assert!(run(&mut s, &mut now, 4, Some(50.0), Some(20.0)).is_empty());
    }

    #[test]
    fn a_silent_relay_does_not_block_the_direct_path() {
        let mut s = Selector::default();
        let mut now = Instant::now();
        let switches = run(&mut s, &mut now, 3, None, Some(20.0));
        assert_eq!(switches, [to(Via::Direct, false)]);
        assert!(run(&mut s, &mut now, 20, None, Some(25.0)).is_empty());
    }

    #[test]
    fn timeouts_scale_with_the_path() {
        assert_eq!(dead_after(None), Duration::from_secs(1));
        assert_eq!(dead_after(Some(20.0)), Duration::from_secs(1));
        assert_eq!(dead_after(Some(500.0)), Duration::from_secs(2));
        assert_eq!(back_margin(20.0), 5.0);
        assert_eq!(back_margin(300.0), 30.0);
    }

    #[test]
    fn non_finite_and_negative_rtts_do_not_panic_or_poison() {
        assert_eq!(dead_after(Some(f64::NAN)), Duration::from_secs(1));
        assert_eq!(dead_after(Some(-10.0)), Duration::from_secs(1));
        assert_eq!(dead_after(Some(f64::INFINITY)), Duration::from_secs(1));
        assert_eq!(back_margin(f64::NAN), 5.0);
        assert_eq!(back_margin(-5.0), 5.0);
        let mut s = Selector::default();
        let now = Instant::now();
        s.sample(Via::Direct, f64::NAN, now);
        s.sample(Via::Direct, -5.0, now);
        s.sample(Via::Direct, f64::INFINITY, now);
        assert_eq!(s.rtt(Via::Direct), None);
    }

    #[test]
    fn three_way_switches_from_bloated_tun_to_physical_bypass_even_while_min_rtt_is_cached() {
        let mut s = Selector::default();
        s.set_path_kind(Via::Direct, PathKind::System);
        s.set_path_kind(Via::DirectAlt, PathKind::PhysicalBypass);
        let mut now = Instant::now();

        // Initially idle TUN is slightly lower RTT than physical, or starts on Direct (TUN)
        for _ in 0..3 {
            now += PROBE_EVERY;
            s.sample(Via::Relay, 250.0, now);
            s.sample(Via::Direct, 195.0, now);
            s.decide(now);
        }
        assert_eq!(s.media(), Via::Direct);

        // Now PhysicalBypass attaches and TUN experiences heavy bufferbloat (540ms vs cached min 195ms)
        let mut switched_to_alt = false;
        for _ in 0..28 {
            now += PROBE_EVERY;
            s.sample(Via::Relay, 250.0, now);
            s.sample(Via::Direct, 540.0, now);
            s.sample(Via::DirectAlt, 205.0, now);
            if let Some(sw) = s.decide(now)
                && sw.to == Via::DirectAlt
            {
                switched_to_alt = true;
            }
        }
        assert!(switched_to_alt, "expected switch from bloated Direct (TUN) to DirectAlt (Physical)");
        assert_eq!(s.media(), Via::DirectAlt);
    }

    #[test]
    fn three_way_switches_away_from_lossy_physical_to_healthy_tun_and_fails_over_cleanly() {
        let mut s = Selector::default();
        s.set_path_kind(Via::Direct, PathKind::PhysicalBypass);
        s.set_path_kind(Via::DirectAlt, PathKind::System);
        let mut now = Instant::now();

        // Establish healthy PhysicalBypass (Via::Direct) + System (Via::DirectAlt)
        for t in 1..=4u64 {
            now += PROBE_EVERY;
            s.on_probe_sent(Via::Relay, t, now);
            s.on_probe_echo(Via::Relay, t, 240.0, now);
            s.on_probe_sent(Via::Direct, t, now);
            s.on_probe_echo(Via::Direct, t, 190.0, now);
            s.on_probe_sent(Via::DirectAlt, t, now);
            s.on_probe_echo(Via::DirectAlt, t, 210.0, now);
            s.decide(now);
        }
        assert_eq!(s.media(), Via::Direct);

        // Now PhysicalBypass begins dropping ~30% of probes while System stays healthy at 210ms.
        let mut switched = false;
        for t in 5..=40u64 {
            now += PROBE_EVERY;
            s.on_probe_sent(Via::Relay, t, now);
            s.on_probe_echo(Via::Relay, t, 240.0, now);

            s.on_probe_sent(Via::Direct, t, now);
            if !t.is_multiple_of(3) {
                s.on_probe_echo(Via::Direct, t, 190.0, now);
            }

            s.on_probe_sent(Via::DirectAlt, t, now);
            s.on_probe_echo(Via::DirectAlt, t, 210.0, now);

            if let Some(sw) = s.decide(now)
                && sw.to == Via::DirectAlt
            {
                switched = true;
            }
        }
        assert!(switched, "expected switch from lossy PhysicalBypass to healthy System direct");
        assert_eq!(s.media(), Via::DirectAlt);

        // Now DirectAlt dies -> immediate failover to Relay (since Direct has loss/cooldown or Relay is ready)
        let sw = s.broken_via(Via::DirectAlt, now);
        assert!(sw.is_some());
        assert!(sw.unwrap().lost);
    }
}
