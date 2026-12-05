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
        while v.front().is_some_and(|t| now - *t >= self.window) {
            v.pop_front();
        }
        v.len()
    }

    pub(super) fn hit(&self, key: K) {
        self.hits
            .lock()
            .entry(key)
            .or_default()
            .push_back(Instant::now());
    }

    pub(super) fn cleanup(&self) {
        let now = Instant::now();
        self.hits.lock().retain(|_, v| {
            while v.front().is_some_and(|t| now - *t >= self.window) {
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
        let mut conns = self.conns.lock();
        let n = conns.entry(key).or_default();
        if *n >= self.cfg.max_conns_per_ip {
            return None;
        }
        *n += 1;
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
