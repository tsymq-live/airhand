use std::time::{Duration, Instant};

use airhand_proto::session::INPUT_MAX_AGE;
use tracing::warn;

pub struct InputClock {
    epoch: Instant,
    base: Option<(i128, Instant)>,
    late_since: Option<Instant>,
    ping_paused: bool,
}

impl Default for InputClock {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            base: None,
            late_since: None,
            ping_paused: false,
        }
    }
}

impl InputClock {
    const DRIFT: i128 = 1000;
    const RESYNC: Duration = Duration::from_secs(5);

    fn offset(&self, t: u64, now: Instant) -> i128 {
        now.saturating_duration_since(self.epoch).as_micros() as i128 - i128::from(t)
    }

    pub fn observe_ping(&mut self, t: u64, now: Instant) {
        if self.late_since.is_some() {
            return;
        }
        let offset = self.offset(t, now);
        match self.base {
            None => {
                self.base = Some((offset, now));
            }
            Some((b, at)) => {
                let drifted = b + now.saturating_duration_since(at).as_micros() as i128 / Self::DRIFT;
                if self.ping_paused {
                    let threshold = (INPUT_MAX_AGE.as_micros() as i128) / 2;
                    if drifted.saturating_sub(offset) <= threshold {
                        self.ping_paused = false;
                        self.base = Some((drifted.min(offset), now));
                    }
                } else {
                    self.base = Some((drifted.min(offset), now));
                }
            }
        }
    }

    pub fn stale(&mut self, t: u64, now: Instant) -> bool {
        let offset = self.offset(t, now);
        let base = match self.base {
            Some((b, at)) => {
                (b + now.saturating_duration_since(at).as_micros() as i128 / Self::DRIFT)
                    .min(offset)
            }
            None => offset,
        };
        let late_us = offset.saturating_sub(base);
        let late = Duration::from_micros(u64::try_from(late_us).unwrap_or(u64::MAX)) > INPUT_MAX_AGE;
        let since = match (late, self.late_since) {
            (false, _) => None,
            (true, since) => Some(since.unwrap_or(now)),
        };
        if since.is_some_and(|s| now.saturating_duration_since(s) > Self::RESYNC) {
            warn!(
                late_ms = late_us / 1000,
                "input has been arriving late for {:?}, the network path got slower: resynchronizing",
                Self::RESYNC
            );
            self.base = Some((offset, now));
            self.late_since = None;
            self.ping_paused = true;
            return false;
        }
        self.base = Some((base, now));
        self.late_since = since;
        late
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clock_at(start: Instant) -> InputClock {
        InputClock {
            epoch: start,
            ..InputClock::default()
        }
    }

    const SKEW: u64 = 1_000_000_000;

    #[test]
    fn input_that_waited_out_a_network_outage_is_stale() {
        let start = Instant::now();
        let mut c = clock_at(start);
        let mut msg =
            |sent: u64, at: u64| c.stale(SKEW + sent * 1000, start + Duration::from_millis(at));
        for i in 0..100 {
            assert!(!msg(i * 100, i * 100 + 30 + (i % 7) * 20));
        }
        let back = 10_000 + 30_000;
        assert!(msg(10_000, back));
        assert!(msg(25_000, back + 1));
        assert!(msg(37_000, back + 2));
        assert!(!msg(39_000, back + 3));
        assert!(!msg(39_990, back + 40));
        assert!(!msg(40_100, 40_100 + 35));
    }

    #[test]
    fn follows_clock_drift_and_a_slower_path() {
        let start = Instant::now();
        let mut c = clock_at(start);
        for s in 0..3600u64 {
            let sent = SKEW + s * 1_000_000 - s * 50;
            assert!(!c.stale(sent, start + Duration::from_millis(s * 1000 + 30)));
        }
        let mut dropped = 0;
        for i in 0..100u64 {
            let at = 3_700_000 + i * 100;
            if c.stale(
                SKEW + (at - 3_030) * 1000 - 3600 * 50,
                start + Duration::from_millis(at),
            ) {
                dropped += 1;
            }
        }
        assert!(dropped > 0 && dropped <= 51, "{dropped}");
        assert!(!c.stale(
            SKEW + (3_720_000 - 3_030) * 1000 - 3600 * 50,
            start + Duration::from_millis(3_720_000)
        ));
    }

    #[test]
    fn extreme_timestamps_do_not_overflow_or_panic() {
        let start = Instant::now();
        let mut c = clock_at(start);
        assert!(!c.stale(0, start));
        assert!(!c.stale(u64::MAX, start + Duration::from_millis(10)));
        assert!(c.stale(0, start + Duration::from_secs(10)));
    }

    #[test]
    fn pings_do_not_prevent_resync_when_input_is_slower_than_pings() {
        let start = Instant::now();
        let mut c = clock_at(start);

        // Baseline established with both ping and input at 30ms RTT.
        for s in 0..5u64 {
            let t_ms = s * 1000;
            c.observe_ping(SKEW + t_ms * 1000, start + Duration::from_millis(t_ms + 30));
            assert!(!c.stale(SKEW + t_ms * 1000, start + Duration::from_millis(t_ms + 30)));
        }

        // Control stream slows down to 3030ms latency while Ping datagrams keep arriving in 30ms every 1s.
        let mut dropped = 0;
        for step in 0..80u64 {
            let at_ms = 5_000 + step * 100;
            if step % 10 == 0 {
                c.observe_ping(SKEW + at_ms * 1000, start + Duration::from_millis(at_ms + 30));
            }
            if c.stale(
                SKEW + (at_ms - 3_000) * 1000,
                start + Duration::from_millis(at_ms + 30),
            ) {
                dropped += 1;
            }
        }
        assert!(dropped > 0 && dropped <= 51, "RESYNC should recover within 5s despite fast pings (dropped={dropped})");

        // After RESYNC, further fast pings must not re-break the resynchronized input stream.
        for step in 80..120u64 {
            let at_ms = 5_000 + step * 100;
            if step % 10 == 0 {
                c.observe_ping(SKEW + at_ms * 1000, start + Duration::from_millis(at_ms + 30));
            }
            assert!(
                !c.stale(
                    SKEW + (at_ms - 3_000) * 1000,
                    start + Duration::from_millis(at_ms + 30),
                ),
                "post-RESYNC input at {at_ms}ms should not be dropped"
            );
        }

        // Once the Control path catches back up to 30ms, ping re-anchoring resumes and delayed old packets are still rejected.
        c.observe_ping(SKEW + 20_000 * 1000, start + Duration::from_millis(20_030));
        assert!(!c.stale(SKEW + 20_100 * 1000, start + Duration::from_millis(20_130)));
        c.observe_ping(SKEW + 21_000 * 1000, start + Duration::from_millis(21_030));
        assert!(!c.stale(SKEW + 21_000 * 1000, start + Duration::from_millis(21_030)));
        assert!(c.stale(SKEW + 18_000 * 1000, start + Duration::from_millis(22_000)));
    }

    #[test]
    fn pings_still_anchor_baseline_before_outage() {
        let start = Instant::now();
        let mut c = clock_at(start);
        c.observe_ping(SKEW + 1000 * 1000, start + Duration::from_millis(1030));
        // Input captured 4s before its delayed arrival should be flagged stale against the ping baseline.
        assert!(c.stale(SKEW + 1000 * 1000, start + Duration::from_millis(5030)));
    }
}
