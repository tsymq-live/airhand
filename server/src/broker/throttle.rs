use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::watch;

use crate::store::now_secs;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BandwidthPoint {
    pub ts: i64,
    pub bytes_per_sec: u64,
}

pub struct BandwidthTracker {
    current: AtomicU64,
    history: Mutex<VecDeque<BandwidthPoint>>,
}

impl Default for BandwidthTracker {
    fn default() -> Self {
        Self {
            current: AtomicU64::new(0),
            history: Mutex::new(VecDeque::with_capacity(64)),
        }
    }
}

impl BandwidthTracker {
    pub fn record(&self, bytes: usize) {
        self.current.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub fn tick_1s(&self) {
        self.tick_1s_with_extra(0);
    }

    pub fn tick_1s_with_extra(&self, extra_bytes_per_sec: u64) {
        let bytes = self
            .current
            .swap(0, Ordering::Relaxed)
            .saturating_add(extra_bytes_per_sec);
        let mut h = self.history.lock().unwrap();
        if h.len() >= 60 {
            h.pop_front();
        }
        h.push_back(BandwidthPoint {
            ts: now_secs(),
            bytes_per_sec: bytes,
        });
    }

    pub fn snapshot(&self) -> (u64, Vec<BandwidthPoint>) {
        let h = self.history.lock().unwrap();
        let current = h
            .back()
            .map(|p| p.bytes_per_sec)
            .unwrap_or_else(|| self.current.load(Ordering::Relaxed));
        (current, h.iter().cloned().collect())
    }
}

struct BucketState {
    tokens: f64,
    last: Instant,
}

pub struct SessionThrottle {
    kbps: Arc<AtomicU64>,
    min_burst: f64,
    state: Mutex<BucketState>,
}

impl SessionThrottle {
    pub fn new(kbps: Arc<AtomicU64>) -> Self {
        Self::with_min_burst(kbps, 4096.0)
    }

    pub fn new_control(kbps: Arc<AtomicU64>) -> Self {
        Self::with_min_burst(kbps, 64.0 * 1024.0)
    }

    fn with_min_burst(kbps: Arc<AtomicU64>, min_burst: f64) -> Self {
        let rate = kbps.load(Ordering::Relaxed) as f64 * 125.0;
        let cap = (rate * 0.25).clamp(min_burst, 256.0 * 1024.0);
        Self {
            kbps,
            min_burst,
            state: Mutex::new(BucketState {
                tokens: cap,
                last: Instant::now(),
            }),
        }
    }

    fn refill(s: &mut BucketState, kbps: u64, min_burst: f64, now: Instant) -> (f64, f64) {
        let rate = kbps as f64 * 125.0;
        let cap = (rate * 0.25).clamp(min_burst, 256.0 * 1024.0);
        let elapsed = now.saturating_duration_since(s.last).as_secs_f64();
        s.last = now;
        s.tokens = (s.tokens + elapsed * rate).min(cap);
        (rate, cap)
    }

    pub async fn acquire(&self, bytes: usize, ended: &mut watch::Receiver<bool>) -> bool {
        let mut remaining = bytes;
        while remaining > 0 {
            if *ended.borrow() {
                return false;
            }
            let kbps = self.kbps.load(Ordering::Relaxed);
            if kbps == 0 {
                return false;
            }
            let wait = {
                let mut s = self.state.lock().unwrap();
                let (rate, cap) = Self::refill(&mut s, kbps, self.min_burst, Instant::now());
                let cap_usize = (cap as usize).max(1);
                let step = remaining.min(cap_usize);
                let need = step as f64;
                if s.tokens >= need {
                    s.tokens -= need;
                    remaining -= step;
                    None
                } else {
                    let deficit = need - s.tokens;
                    let secs = (deficit / rate.max(1.0)).min(0.25);
                    Some(Duration::from_secs_f64(secs.max(0.002)))
                }
            };
            if let Some(d) = wait {
                tokio::select! {
                    _ = ended.wait_for(|e| *e) => return false,
                    _ = tokio::time::sleep(d) => {}
                }
            }
        }
        true
    }

    pub fn try_consume_datagram(&self, bytes: usize) -> bool {
        let kbps = self.kbps.load(Ordering::Relaxed);
        if kbps == 0 {
            return false;
        }
        let mut s = self.state.lock().unwrap();
        let _ = Self::refill(&mut s, kbps, self.min_burst, Instant::now());
        let need = bytes as f64;
        if s.tokens >= need {
            s.tokens -= need;
            true
        } else {
            false
        }
    }
}
