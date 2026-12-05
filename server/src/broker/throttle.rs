//! 纯游客会话中转限速器（令牌桶）与实时中转带宽采样器。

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

/// 全局实时中转带宽统计器（每秒采样一次，保留最近 60 秒）。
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

/// 单会话令牌桶限速器，直接引用热配置的 `guest_relay_kbps` 原子整数。
///
/// * `kbps == 0`：管理员动态关闭了纯游客中转，正在进行的流量立即中止（[`SessionThrottle::acquire`] 返回 `false`）；
/// * `kbps > 0`：维持 `kbps * 125` B/s 的长期平均速率（如 `1000 kbps = 125,000 B/s = 1 Mbps`）。
pub struct SessionThrottle {
    kbps: Arc<AtomicU64>,
    state: Mutex<BucketState>,
}

impl SessionThrottle {
    pub fn new(kbps: Arc<AtomicU64>) -> Self {
        let rate = kbps.load(Ordering::Relaxed) as f64 * 125.0;
        let cap = (rate * 0.25).max(32.0 * 1024.0);
        Self {
            kbps,
            state: Mutex::new(BucketState {
                tokens: cap,
                last: Instant::now(),
            }),
        }
    }

    fn refill(s: &mut BucketState, kbps: u64, now: Instant) -> (f64, f64) {
        let rate = kbps as f64 * 125.0;
        let cap = (rate * 0.25).max(32.0 * 1024.0);
        let elapsed = now.saturating_duration_since(s.last).as_secs_f64();
        s.last = now;
        s.tokens = (s.tokens + elapsed * rate).min(cap);
        (rate, cap)
    }

    /// 获取发送 `bytes` 字节的发送许可；若会话结束或管理员将 `kbps` 调为 `0` 则返回 `false`。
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
                let (rate, cap) = Self::refill(&mut s, kbps, Instant::now());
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

    /// 音频数据报的非阻塞配额检查：超限时直接丢弃，不阻塞转发循环。
    pub fn try_consume_datagram(&self, bytes: usize) -> bool {
        let kbps = self.kbps.load(Ordering::Relaxed);
        if kbps == 0 {
            return false;
        }
        let mut s = self.state.lock().unwrap();
        let _ = Self::refill(&mut s, kbps, Instant::now());
        let need = bytes as f64;
        if s.tokens >= need {
            s.tokens -= need;
            true
        } else {
            false
        }
    }
}
