use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;

use super::Via;

pub const PROBE_EVERY: Duration = Duration::from_millis(250);
pub const SAMPLES: usize = 40;
const MIN_SAMPLES: usize = 3;
pub const PREFER_DIRECT_MS: f64 = 2.0;
pub const SWITCH_AFTER: Duration = Duration::from_secs(2);
pub const SWITCH_BACK_AFTER: Duration = Duration::from_secs(3);
pub const HOLD_AFTER_LOSS: Duration = Duration::from_secs(5);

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
    last: Option<Instant>,
}

impl Path {
    fn sample(&mut self, rtt_ms: f64, now: Instant) {
        if !rtt_ms.is_finite() || rtt_ms < 0.0 {
            return;
        }
        if self.rtts.len() == SAMPLES {
            self.rtts.pop_front();
        }
        self.rtts.push_back(rtt_ms);
        self.last = Some(now);
    }

    fn rtt(&self) -> Option<f64> {
        if self.rtts.len() < MIN_SAMPLES {
            return None;
        }
        self.rtts.iter().copied().reduce(f64::min)
    }

    fn alive(&self, now: Instant) -> bool {
        self.last
            .is_some_and(|t| now.saturating_duration_since(t) < dead_after(self.rtt()))
    }
}

pub struct Selector {
    relay: Path,
    direct: Path,
    media: Via,
    better_since: Option<Instant>,
    hold_until: Option<Instant>,
    used_direct: bool,
}

impl Default for Selector {
    fn default() -> Self {
        Self {
            relay: Path::default(),
            direct: Path::default(),
            media: Via::Relay,
            better_since: None,
            hold_until: None,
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

    fn path(&self, via: Via) -> &Path {
        match via {
            Via::Relay => &self.relay,
            Via::Direct => &self.direct,
        }
    }

    pub fn sample(&mut self, via: Via, rtt_ms: f64, now: Instant) {
        match via {
            Via::Relay => self.relay.sample(rtt_ms, now),
            Via::Direct => self.direct.sample(rtt_ms, now),
        }
    }

    pub fn broken(&mut self, now: Instant) -> Switch {
        self.direct.last = None;
        self.media = Via::Relay;
        self.better_since = None;
        self.hold_until = Some(now + HOLD_AFTER_LOSS);
        Switch {
            to: Via::Relay,
            lost: true,
        }
    }

    pub fn decide(&mut self, now: Instant) -> Option<Switch> {
        let direct_alive = self.direct.alive(now);
        let (to, lost) = match self.media {
            Via::Direct if !direct_alive => (Via::Relay, true),
            Via::Direct => {
                let (Some(d), Some(r)) = (self.direct.rtt(), self.relay.rtt()) else {
                    self.better_since = None;
                    return None;
                };
                if !(self.relay.alive(now) && r + back_margin(r) < d) {
                    self.better_since = None;
                    return None;
                }
                let since = *self.better_since.get_or_insert(now);
                if now.saturating_duration_since(since) < SWITCH_BACK_AFTER {
                    return None;
                }
                (Via::Relay, false)
            }
            Via::Relay => {
                let held = self.hold_until.is_some_and(|t| now < t);
                let Some(d) = self.direct.rtt().filter(|_| direct_alive && !held) else {
                    self.better_since = None;
                    return None;
                };
                let better = match self.relay.rtt() {
                    Some(r) if self.relay.alive(now) => d <= r + PREFER_DIRECT_MS,
                    _ => true,
                };
                if !better {
                    self.better_since = None;
                    return None;
                }
                let since = *self.better_since.get_or_insert(now);
                if self.used_direct && now.saturating_duration_since(since) < SWITCH_AFTER {
                    return None;
                }
                self.used_direct = true;
                (Via::Direct, false)
            }
        };
        self.media = to;
        self.better_since = None;
        if lost {
            self.hold_until = Some(now + HOLD_AFTER_LOSS);
        }
        Some(Switch { to, lost })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
