use std::time::{Duration, Instant};

pub const MARK_EVERY: Duration = Duration::from_millis(250);

pub const KEY_REPEAT_MIN: Duration = Duration::from_millis(50);
const KEY_REPORT_TTL: Duration = Duration::from_secs(5);

#[derive(Debug, Default, Clone, Copy)]
pub struct KeyframeGate {
    first: Option<(u32, Instant)>,
}

impl KeyframeGate {
    pub fn confirm(&mut self, decoded: u32, now: Instant) -> bool {
        match self.first {
            Some((d, at)) if d == decoded && now.saturating_duration_since(at) < KEY_REPORT_TTL => {
                let again = now.saturating_duration_since(at) >= KEY_REPEAT_MIN;
                if again {
                    self.first = None;
                }
                again
            }
            _ => {
                self.first = Some((decoded, now));
                false
            }
        }
    }
}

pub fn recover_wait(srtt_ms: f64) -> Duration {
    let srtt = if srtt_ms.is_finite() {
        srtt_ms
    } else {
        100.0
    };
    Duration::from_secs_f64(((srtt * 2.0 + 100.0) / 1000.0).max(0.3))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LtrReport {
    pub marked: Option<u8>,
    pub used: u16,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Plan {
    pub key: bool,
    pub mark: Option<u8>,
    pub recover: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Slot {
    seq: u32,
    valid: bool,
}

#[derive(Debug, Clone, Copy)]
struct Recovery {
    seq: u32,
    base: Option<u32>,
    at: Instant,
}

fn after(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

#[derive(Debug, Default)]
pub struct Refs {
    slots: Vec<Option<Slot>>,
    last: Option<u32>,
    marked_at: Option<Instant>,
    acked: Option<u32>,
    pending: Option<u32>,
    recovered: Option<Recovery>,
    unreliable: bool,
    key_gate: KeyframeGate,
}

impl Refs {
    pub fn acked(&mut self, seq: u32) {
        if self.acked.is_none_or(|a| after(seq, a)) {
            self.acked = Some(seq);
        }
    }

    pub fn lost(&mut self, decoded: u32, srtt_ms: f64, now: Instant) -> bool {
        if let Some(r) = self.recovered
            && after(r.seq, decoded)
            && r.base.is_none_or(|b| !after(b, decoded))
            && now.saturating_duration_since(r.at) < recover_wait(srtt_ms)
        {
            return false;
        }
        if self.usable_slot(decoded).is_none() && !self.key_gate.confirm(decoded, now) {
            return false;
        }
        self.pending = Some(decoded);
        true
    }

    fn usable_slot(&self, decoded: u32) -> Option<u8> {
        if self.unreliable {
            return None;
        }
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| Some((i, (*s)?)))
            .filter(|(_, s)| s.valid && !after(s.seq, decoded))
            .max_by_key(|(_, s)| s.seq.wrapping_sub(decoded) as i32)
            .map(|(i, _)| i as u8)
    }

    pub fn recovering(&self) -> bool {
        self.pending.is_some()
    }

    pub fn plan(&mut self, slots: u8, now: Instant) -> Plan {
        let slots = slots.min(u16::BITS as u8);
        if self.slots.len() != slots as usize {
            self.slots = vec![None; slots as usize];
            self.marked_at = None;
        }
        if let Some(decoded) = self.pending {
            return match self.usable_slot(decoded) {
                Some(i) => Plan {
                    recover: Some(i),
                    ..Plan::default()
                },
                None => Plan {
                    key: true,
                    ..Plan::default()
                },
            };
        }
        if slots == 0 || self.unreliable {
            return Plan::default();
        }
        Plan {
            mark: self.mark_due(now),
            ..Plan::default()
        }
    }

    fn mark_due(&self, now: Instant) -> Option<u8> {
        if let Some(i) = self.slots.iter().position(|s| !s.is_some_and(|s| s.valid)) {
            return Some(i as u8);
        }
        if self.marked_at.is_some_and(|t| now < t + MARK_EVERY) {
            return None;
        }
        let newest = self
            .slots
            .iter()
            .flatten()
            .map(|s| s.seq)
            .reduce(|a, b| if after(b, a) { b } else { a })?;
        if !self.acked.is_some_and(|a| !after(newest, a)) {
            return None;
        }
        let oldest = self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| Some((i, (*s)?.seq)))
            .min_by_key(|(_, seq)| seq.wrapping_sub(newest) as i32)?;
        Some(oldest.0 as u8)
    }

    pub fn encoded(
        &mut self,
        seq: u32,
        key: bool,
        plan: Plan,
        report: Option<LtrReport>,
        now: Instant,
    ) -> Option<u32> {
        let reference = if key {
            self.slots.iter_mut().for_each(|s| *s = None);
            self.pending = None;
            self.key_gate = KeyframeGate::default();
            self.recovered = Some(Recovery {
                seq,
                base: None,
                at: now,
            });
            None
        } else if let Some(i) = plan.recover {
            let base = self.slots.get(i as usize).copied().flatten().map(|s| s.seq);
            match (base, report) {
                (Some(base), Some(r)) if 1u16.checked_shl(u32::from(i)) == Some(r.used) => {
                    for (j, s) in self.slots.iter_mut().enumerate() {
                        if j != i as usize
                            && let Some(s) = s
                        {
                            s.valid = false;
                        }
                    }
                    self.pending = None;
                    self.recovered = Some(Recovery {
                        seq,
                        base: Some(base),
                        at: now,
                    });
                    Some(base)
                }
                _ => {
                    tracing::warn!(
                        ?report,
                        slot = i,
                        "the encoder didn't recover from the long-term reference frame, using keyframes"
                    );
                    self.unreliable = true;
                    self.last
                }
            }
        } else {
            self.last
        };
        if let Some(i) = report.and_then(|r| r.marked)
            && let Some(s) = self.slots.get_mut(i as usize)
        {
            *s = Some(Slot { seq, valid: true });
        }
        if plan.mark.is_some() {
            self.marked_at = Some(now);
        }
        self.last = Some(seq);
        reference
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Encoder {
        slots: u8,
        auto: u8,
    }

    impl Encoder {
        fn encode(&mut self, plan: Plan, forced: bool) -> (bool, LtrReport) {
            let key = plan.key || forced;
            if key {
                self.auto = 0;
            }
            let mut r = LtrReport::default();
            if let Some(i) = plan.recover.filter(|_| !key) {
                r.used = 1 << i;
            }
            if self.auto < self.slots {
                r.marked = Some(self.auto);
                self.auto += 1;
            } else if let Some(i) = plan.mark {
                r.marked = Some(i);
            }
            (key, r)
        }
    }

    struct Sim {
        refs: Refs,
        enc: Encoder,
        seq: u32,
        now: Instant,
    }

    impl Sim {
        fn new(slots: u8) -> Self {
            Self {
                refs: Refs::default(),
                enc: Encoder { slots, auto: 0 },
                seq: 0,
                now: Instant::now(),
            }
        }

        fn frame(&mut self, forced: bool) -> (u32, bool, Option<u32>) {
            self.now += Duration::from_millis(100);
            let plan = self.refs.plan(self.enc.slots, self.now);
            let (key, report) = self.enc.encode(plan, forced);
            self.seq += 1;
            let report = (self.enc.slots > 0).then_some(report);
            let r = self.refs.encoded(self.seq, key, plan, report, self.now);
            (self.seq, key, r)
        }
    }

    #[test]
    fn delta_frames_reference_the_previous_one() {
        let mut s = Sim::new(0);
        assert_eq!(s.frame(true), (1, true, None));
        assert_eq!(s.frame(false), (2, false, Some(1)));
        assert_eq!(s.frame(false), (3, false, Some(2)));
    }

    #[test]
    fn without_long_term_references_recovery_is_a_keyframe() {
        let mut s = Sim::new(0);
        for _ in 0..4 {
            s.frame(false);
        }
        assert!(!s.refs.lost(2, 50.0, s.now));
        assert!(!s.refs.recovering());
        assert_eq!(s.frame(false), (5, false, Some(4)));
        assert!(!s.refs.lost(2, 50.0, s.now - Duration::from_millis(90)));
        assert!(s.refs.lost(2, 50.0, s.now + Duration::from_millis(100)));
        assert!(s.refs.recovering());
        assert_eq!(s.frame(false), (6, true, None));
        assert!(!s.refs.recovering());
        assert_eq!(s.frame(false), (7, false, Some(6)));
        assert!(!s.refs.lost(5, 50.0, s.now + recover_wait(50.0)));
        assert!(!s.refs.lost(7, 50.0, s.now + recover_wait(50.0)));
        assert!(
            s.refs
                .lost(7, 50.0, s.now + recover_wait(50.0) + KEY_REPEAT_MIN)
        );
    }

    #[test]
    fn an_old_first_report_is_forgotten() {
        let mut g = KeyframeGate::default();
        let t0 = Instant::now();
        assert!(!g.confirm(3, t0));
        assert!(!g.confirm(3, t0 + KEY_REPORT_TTL));
        assert!(g.confirm(3, t0 + KEY_REPORT_TTL + KEY_REPEAT_MIN));
        assert!(!g.confirm(3, t0 + KEY_REPORT_TTL * 2));
    }

    #[test]
    fn recovery_uses_the_newest_slot_the_controller_has() {
        let mut s = Sim::new(2);
        s.frame(true);
        s.frame(false);
        for _ in 3..=6 {
            s.frame(false);
        }
        s.refs.acked(6);
        assert_eq!(s.refs.plan(2, s.now + MARK_EVERY).mark, Some(0));
        assert_eq!(s.frame(false), (7, false, Some(6)));
        assert_eq!(
            s.refs.slots[0],
            Some(Slot {
                seq: 7,
                valid: true
            })
        );
        for _ in 8..=10 {
            assert_eq!(s.refs.plan(2, s.now + MARK_EVERY).mark, None);
            s.frame(false);
        }
        assert!(s.refs.lost(5, 50.0, s.now));
        assert_eq!(s.frame(false), (11, false, Some(2)));
        assert!(!s.refs.slots[0].unwrap().valid);
        assert_eq!(s.frame(false), (12, false, Some(11)));
        assert!(!s.refs.lost(5, 50.0, s.now));
        assert!(s.refs.lost(5, 50.0, s.now + recover_wait(50.0)));
        assert_eq!(s.frame(false), (13, false, Some(2)));
    }

    #[test]
    fn no_usable_slot_means_a_keyframe() {
        let mut s = Sim::new(2);
        s.frame(true);
        s.frame(false);
        s.frame(false);
        assert!(!s.refs.lost(0, 50.0, s.now));
        let later = s.now + recover_wait(50.0);
        assert!(!s.refs.lost(0, 50.0, later));
        assert!(s.refs.lost(0, 50.0, later + KEY_REPEAT_MIN));
        assert_eq!(s.frame(false), (4, true, None));
        assert_eq!(
            s.refs.slots[0],
            Some(Slot {
                seq: 4,
                valid: true
            })
        );
        assert_eq!(s.frame(false), (5, false, Some(4)));
        assert!(!s.refs.lost(0, 50.0, s.now));
    }

    #[test]
    fn an_encoder_that_ignores_recovery_falls_back_to_keyframes() {
        let mut r = Refs::default();
        let now = Instant::now();
        let mark = |i| {
            Some(LtrReport {
                marked: Some(i),
                used: 0,
            })
        };
        r.plan(2, now);
        r.encoded(1, true, Plan::default(), mark(0), now);
        r.encoded(2, false, Plan::default(), mark(1), now);
        r.encoded(3, false, Plan::default(), Some(LtrReport::default()), now);
        assert!(r.lost(2, 50.0, now));
        let plan = r.plan(2, now);
        assert_eq!(plan.recover, Some(1));
        let bad = Some(LtrReport {
            marked: None,
            used: 0b11,
        });
        assert_eq!(r.encoded(4, false, plan, bad, now), Some(3));
        assert!(r.plan(2, now).key);
        assert_eq!(
            r.encoded(
                5,
                true,
                Plan {
                    key: true,
                    ..Plan::default()
                },
                None,
                now
            ),
            None
        );
        assert_eq!(r.plan(2, now + MARK_EVERY * 10), Plan::default());
    }

    #[test]
    fn sequence_numbers_wrap() {
        let mut r = Refs::default();
        let now = Instant::now();
        r.plan(2, now);
        let mark = |i| {
            Some(LtrReport {
                marked: Some(i),
                used: 0,
            })
        };
        r.encoded(u32::MAX - 1, true, Plan::default(), mark(0), now);
        r.encoded(u32::MAX, false, Plan::default(), mark(1), now);
        r.encoded(0, false, Plan::default(), Some(LtrReport::default()), now);
        r.encoded(1, false, Plan::default(), Some(LtrReport::default()), now);
        assert!(r.lost(0, 50.0, now));
        assert_eq!(r.plan(2, now).recover, Some(1));
    }

    #[test]
    fn high_slot_counts_clamp_safely_without_shift_overflow() {
        let mut r = Refs::default();
        let now = Instant::now();
        let p = r.plan(32, now);
        assert_eq!(p.mark, Some(0));
        r.encoded(1, true, Plan::default(), None, now);
        for s in 2..=20 {
            let mark_slot = (s - 2) as u8;
            let plan = r.plan(32, now);
            r.encoded(
                s,
                false,
                plan,
                Some(LtrReport {
                    marked: (mark_slot < 20).then_some(mark_slot),
                    used: 0,
                }),
                now,
            );
        }
        assert!(r.lost(16, 50.0, now));
        let recover_plan = r.plan(32, now);
        assert!(recover_plan.recover.is_none_or(|i| i < 16));
        let _ = r.encoded(21, false, recover_plan, None, now);
    }
}
