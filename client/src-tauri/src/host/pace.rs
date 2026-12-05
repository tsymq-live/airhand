use std::time::{Duration, Instant};

pub struct Pacer {
    period: Duration,
    next: Option<Instant>,
}

impl Pacer {
    pub fn new(fps: u8) -> Self {
        Self {
            period: period(fps),
            next: None,
        }
    }

    pub fn set_fps(&mut self, fps: u8) {
        self.period = period(fps);
    }

    pub fn wait(&self, now: Instant) -> Duration {
        self.next
            .and_then(|next| next.checked_sub(self.period / 4))
            .map_or(Duration::ZERO, |earliest| {
                earliest.saturating_duration_since(now)
            })
    }

    pub fn done(&mut self, stamp: Instant) {
        let base = match self.next {
            Some(next) => stamp.max(next.checked_sub(self.period / 64).unwrap_or(next)),
            None => stamp,
        };
        self.next = Some(base + self.period);
    }
}

fn period(fps: u8) -> Duration {
    Duration::from_secs(1) / fps.max(1) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    const FPS: u8 = 60;
    const T: f64 = 1000.0 / FPS as f64;

    fn capture(hz: f64, secs: u64) -> Vec<(u64, u64)> {
        let source = (1e9 / hz).round() as u64;
        let t0 = Instant::now();
        let at = |ns: u64| t0 + Duration::from_nanos(ns);
        let mut p = Pacer::new(FPS);
        let start = 1_000_000_000;
        let mut now = start;
        let mut got: Vec<(u64, u64)> = Vec::new();
        while now < start + secs * 1_000_000_000 {
            now += p.wait(at(now)).as_nanos() as u64;
            let latest = now / source * source;
            let stamp = if got.last().is_none_or(|&(s, _)| latest > s) {
                latest
            } else {
                latest + source
            };
            now = now.max(stamp);
            got.push((stamp, now));
            p.done(at(stamp));
            now += 3_000_000;
        }
        got
    }

    #[test]
    fn a_source_at_the_frame_rate_is_never_delayed() {
        for hz in [60.0, 59.94, 60.001] {
            let got = capture(hz, 10);
            let source = (1e9 / hz).round() as u64;
            let n = got.len() as f64;
            assert!(n >= 10.0 * hz - 1.0, "{hz} Hz: {n}");
            for w in got.windows(2).skip(1) {
                assert_eq!(w[1].0 - w[0].0, source, "{hz} Hz: skipped at {w:?}");
                assert_eq!(w[1].1, w[1].0, "{hz} Hz: delayed at {w:?}");
            }
        }
    }

    #[test]
    fn a_faster_source_is_thinned_to_the_frame_rate() {
        for hz in [120.0, 144.0, 240.0] {
            let got = capture(hz, 10);
            let fps = got.len() as f64 / 10.0;
            assert!((58.0..=62.0).contains(&fps), "{hz} Hz: {fps} fps");
            let source = (1e9 / hz).round() as u64;
            for &(stamp, now) in &got {
                assert!(now - stamp < source, "{hz} Hz: {stamp} at {now}");
            }
        }
    }

    #[test]
    fn after_a_pause_the_timeline_restarts() {
        let t0 = Instant::now();
        let mut p = Pacer::new(FPS);
        assert_eq!(p.wait(t0), Duration::ZERO);
        p.done(t0);
        assert!(p.wait(t0) > Duration::from_millis(12));
        let later = t0 + Duration::from_secs(5);
        assert_eq!(p.wait(later), Duration::ZERO);
        p.done(later);
        let w = p.wait(later).as_secs_f64() * 1000.0;
        assert!((w - T * 0.75).abs() < 0.01, "{w}");
        p.set_fps(30);
        p.done(later);
        let w = p.wait(later).as_secs_f64() * 1000.0;
        assert!(w > 20.0, "{w}");
    }
}
