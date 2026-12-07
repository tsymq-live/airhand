use std::time::{Duration, Instant};

use airhand_proto::session::INPUT_MAX_AGE;
use tracing::warn;

pub struct InputClock {
    epoch: Instant,
    base: Option<(i128, Instant)>,
    late_since: Option<Instant>,
}

impl Default for InputClock {
    fn default() -> Self {
        Self {
            epoch: Instant::now(),
            base: None,
            late_since: None,
        }
    }
}

impl InputClock {
    const DRIFT: i128 = 1000;
    const RESYNC: Duration = Duration::from_secs(5);

    pub fn stale(&mut self, t: u64, now: Instant) -> bool {
        let offset = now.saturating_duration_since(self.epoch).as_micros() as i128 - i128::from(t);
        let base = match self.base {
            Some((b, at)) => {
                (b + now.saturating_duration_since(at).as_micros() as i128 / Self::DRIFT)
                    .min(offset)
            }
            None => offset,
        };
        let late =
            Duration::from_micros(u64::try_from(offset.saturating_sub(base)).unwrap_or(u64::MAX))
                > INPUT_MAX_AGE;
        let since = match (late, self.late_since) {
            (false, _) => None,
            (true, since) => Some(since.unwrap_or(now)),
        };
        if since.is_some_and(|s| now.saturating_duration_since(s) > Self::RESYNC) {
            warn!(
                "input has been arriving late for {:?}, the network path got slower: resynchronizing",
                Self::RESYNC
            );
            self.base = Some((offset, now));
            self.late_since = None;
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
}
