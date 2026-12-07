use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::Broker;
use super::lock::{Rank, Ranked};

pub(super) const FAIL_WINDOW: Duration = Duration::from_secs(10 * 60);
pub(super) const FAIL_LIMIT: usize = 20;

pub(super) const NEW_CODE_WINDOW: Duration = Duration::from_secs(10 * 60);

pub(super) const CONNECT_WINDOW: Duration = Duration::from_secs(60);

pub(super) struct SlotGuard(Arc<AtomicUsize>);

impl SlotGuard {
    pub(super) fn take(sessions: &Arc<AtomicUsize>) -> (Self, usize) {
        let before = sessions.fetch_add(1, Ordering::AcqRel);
        (Self(sessions.clone()), before)
    }
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(super) struct ConnSlot<'a> {
    conns: &'a Ranked<HashMap<IpAddr, usize>>,
    key: IpAddr,
}

impl Drop for ConnSlot<'_> {
    fn drop(&mut self) {
        let mut conns = self.conns.lock();
        if let Some(n) = conns.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                conns.remove(&self.key);
            }
        }
    }
}

const MAX_LIMITER_KEYS: usize = 50_000;
const MAX_EVENTS_PER_KEY: usize = 4096;

pub(super) struct Limiter<K = IpAddr> {
    window: Duration,
    hits: Ranked<HashMap<K, VecDeque<Instant>>>,
}

impl<K: Hash + Eq> Limiter<K> {
    pub(super) fn new(rank: Rank, window: Duration) -> Self {
        Self {
            window,
            hits: Ranked::default_with(rank),
        }
    }

    pub(super) fn count(&self, key: K) -> usize {
        let now = Instant::now();
        let mut hits = self.hits.lock();
        let Some(v) = hits.get_mut(&key) else {
            return 0;
        };
        while v
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= self.window)
        {
            v.pop_front();
        }
        v.len()
    }

    pub(super) fn hit(&self, key: K) {
        let now = Instant::now();
        let mut hits = self.hits.lock();
        if !hits.contains_key(&key) && hits.len() >= MAX_LIMITER_KEYS {
            hits.retain(|_, v| {
                while v
                    .front()
                    .is_some_and(|t| now.saturating_duration_since(*t) >= self.window)
                {
                    v.pop_front();
                }
                !v.is_empty()
            });
            if hits.len() >= MAX_LIMITER_KEYS {
                return;
            }
        }
        let v = hits.entry(key).or_default();
        while v
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= self.window)
        {
            v.pop_front();
        }
        while v.len() >= MAX_EVENTS_PER_KEY {
            v.pop_front();
        }
        v.push_back(now);
    }

    pub(super) fn cleanup(&self) {
        let now = Instant::now();
        self.hits.lock().retain(|_, v| {
            while v
                .front()
                .is_some_and(|t| now.saturating_duration_since(*t) >= self.window)
            {
                v.pop_front();
            }
            !v.is_empty()
        });
    }
}

pub(super) fn registration_key(ip: IpAddr) -> IpAddr {
    match limiter_key(ip) {
        IpAddr::V6(v6) => {
            let mut seg = v6.segments();
            seg[3..].fill(0);
            IpAddr::V6(seg.into())
        }
        v4 => v4,
    }
}

pub(super) fn limiter_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(v4) => IpAddr::V4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return IpAddr::V4(v4);
            }
            let mut seg = v6.segments();
            seg[4..].fill(0);
            IpAddr::V6(seg.into())
        }
    }
}

impl Broker {
    pub(super) fn admit(&self, key: IpAddr) -> Option<ConnSlot<'_>> {
        let limit = self.cfg.max_conns_per_ip.max(1);
        let mut conns = self.conns.lock();
        let cur = conns.get(&key).copied().unwrap_or(0);
        if cur >= limit {
            return None;
        }
        conns.insert(key, cur + 1);
        Some(ConnSlot {
            conns: &self.conns,
            key,
        })
    }

    pub(super) fn failure_count(&self, ip: IpAddr) -> usize {
        self.failures.count(ip)
    }

    pub(super) fn record_failure(&self, ip: IpAddr) {
        self.failures.hit(ip);
    }
}
