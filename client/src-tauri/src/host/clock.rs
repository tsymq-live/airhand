use std::sync::LazyLock;
use std::time::{Duration, Instant};

static EPOCH: LazyLock<Instant> = LazyLock::new(|| {
    let now = Instant::now();
    now.checked_sub(Duration::from_secs(60)).unwrap_or(now)
});

pub fn init() {
    LazyLock::force(&EPOCH);
}

pub fn us(t: Instant) -> u64 {
    t.saturating_duration_since(*EPOCH).as_micros() as u64
}

#[cfg(any(windows, target_os = "macos"))]
const MAX_AGE: Duration = Duration::from_secs(5);

#[cfg(target_os = "macos")]
pub fn ago(age_secs: f64) -> Option<Instant> {
    if !age_secs.is_finite() {
        return None;
    }
    let age = Duration::from_secs_f64(age_secs.max(0.0));
    if age > MAX_AGE {
        return None;
    }
    Instant::now().checked_sub(age)
}

#[cfg(windows)]
pub fn from_qpc(ticks: i64) -> Option<Instant> {
    let (now, freq) = qpc();
    from_age(now.checked_sub(ticks)?, freq)
}

#[cfg(windows)]
pub fn from_qpc_100ns(t: u64) -> Option<Instant> {
    let (now, freq) = qpc();
    let now_100ns = (now as i128 * 10_000_000 / freq as i128) as i64;
    from_age(now_100ns.checked_sub(t as i64)?, 10_000_000)
}

#[cfg(windows)]
fn qpc() -> (i64, i64) {
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    let (mut now, mut freq) = (0i64, 0i64);
    unsafe {
        let _ = QueryPerformanceFrequency(&mut freq);
        let _ = QueryPerformanceCounter(&mut now);
    }
    (now, freq.max(1))
}

#[cfg(windows)]
fn from_age(age: i64, freq: i64) -> Option<Instant> {
    let age = Duration::from_nanos((age.max(0) as i128 * 1_000_000_000 / freq as i128) as u64);
    if age > MAX_AGE {
        return None;
    }
    Instant::now().checked_sub(age)
}

#[cfg(all(test, target_os = "macos"))]
mod mac_tests {
    use super::*;

    #[test]
    fn ago_conversion() {
        let t = ago(0.1).unwrap();
        let elapsed = t.elapsed().as_secs_f64();
        assert!((0.099..0.105).contains(&elapsed), "{elapsed}");
        assert!(ago(-0.01).unwrap().elapsed() < Duration::from_millis(5));
        assert!(ago(60.0).is_none(), "过旧的时间戳应被拒绝");
        assert!(ago(f64::NAN).is_none());
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn qpc_conversion() {
        let (now, freq) = qpc();
        let t = from_qpc(now - freq / 10).unwrap();
        let ago = t.elapsed().as_secs_f64();
        assert!((0.099..0.105).contains(&ago), "{ago}");

        let now_100ns = (now as i128 * 10_000_000 / freq as i128) as u64;
        let t = from_qpc_100ns(now_100ns - 500_000).unwrap();
        let ago = t.elapsed().as_secs_f64();
        assert!((0.049..0.055).contains(&ago), "{ago}");

        assert!(from_qpc(now - freq * 60).is_none(), "过旧的时间戳应被拒绝");
        init();
        let u = us(Instant::now());
        assert!(u >= 60_000_000, "零点之前应留有余量: {u}");
    }
}
