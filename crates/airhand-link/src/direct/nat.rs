use std::collections::HashSet;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use airhand_proto::session::{
    DirectNatInfo, NAT_CONE, NAT_OPEN, NAT_SYMMETRIC_RAND, NAT_SYMMETRIC_SEQ, NAT_UNKNOWN,
};

use super::Punch;

const REFLEX_TIMEOUT: Duration = Duration::from_millis(700);
const MAX_V4_REFLECTORS: usize = 3;
const MAX_V6_REFLECTORS: usize = 2;
const MAX_SEQ_DELTA: i32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NatKind {
    Unknown,
    Open,
    Cone,
    SymmetricSeq(i32),
    SymmetricRand,
}

impl NatKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Open => "open",
            Self::Cone => "cone",
            Self::SymmetricSeq(_) => "symmetric_seq",
            Self::SymmetricRand => "symmetric_rand",
        }
    }

    pub(crate) fn wire_kind(self) -> u8 {
        match self {
            Self::Unknown => NAT_UNKNOWN,
            Self::Open => NAT_OPEN,
            Self::Cone => NAT_CONE,
            Self::SymmetricSeq(_) => NAT_SYMMETRIC_SEQ,
            Self::SymmetricRand => NAT_SYMMETRIC_RAND,
        }
    }

    pub(crate) fn port_delta(self) -> i32 {
        match self {
            Self::SymmetricSeq(delta) => delta,
            _ => 0,
        }
    }

    pub(crate) fn from_wire(info: DirectNatInfo) -> Self {
        match info.kind {
            NAT_OPEN => Self::Open,
            NAT_CONE => Self::Cone,
            NAT_SYMMETRIC_SEQ => {
                if info.port_delta != 0 && info.port_delta.abs() <= 64 {
                    Self::SymmetricSeq(info.port_delta)
                } else {
                    Self::SymmetricRand
                }
            }
            NAT_SYMMETRIC_RAND => Self::SymmetricRand,
            _ => Self::Unknown,
        }
    }

    pub(crate) fn is_symmetric(self) -> bool {
        matches!(self, Self::SymmetricSeq(_) | Self::SymmetricRand)
    }

    pub(crate) fn is_cone_like(self) -> bool {
        matches!(self, Self::Open | Self::Cone)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NatProfile {
    pub kind: NatKind,
    pub additional: Vec<SocketAddr>,
    pub observed_v4: Option<SocketAddr>,
    pub observed_v6: Option<SocketAddr>,
    pub port_mapped: Option<SocketAddr>,
    pub primary_observed: SocketAddr,
}

impl NatProfile {
    pub(crate) fn to_wire(&self) -> DirectNatInfo {
        DirectNatInfo {
            kind: self.kind.wire_kind(),
            port_delta: self.kind.port_delta(),
        }
    }
}

pub(crate) async fn probe_nat(
    punch: &Punch,
    fallback_observed: SocketAddr,
    reflectors: &[SocketAddr],
    port_mapped: Option<SocketAddr>,
    round: u32,
) -> NatProfile {
    probe_socket(punch, fallback_observed, reflectors, port_mapped, true, round).await
}

// Only the signaling socket owns the server-observed fallback mapping.
pub(super) async fn probe_socket(
    punch: &Punch,
    fallback_observed: SocketAddr,
    reflectors: &[SocketAddr],
    port_mapped: Option<SocketAddr>,
    signaling: bool,
    round: u32,
) -> NatProfile {
    let fallback = super::canonical(fallback_observed);
    let port_mapped = port_mapped.map(super::canonical);

    let fallback_v4 = (signaling && fallback.is_ipv4()).then_some(fallback);
    let fallback_v6 = (signaling && fallback.is_ipv6()).then_some(fallback);

    if !punch.is_active() {
        return NatProfile {
            kind: NatKind::Unknown,
            additional: Vec::new(),
            observed_v4: fallback_v4,
            observed_v6: fallback_v6,
            port_mapped,
            primary_observed: fallback,
        };
    }

    let local = punch.local_addr().ok().map(super::canonical);
    let v4_targets = select_reflectors(reflectors, true, MAX_V4_REFLECTORS);
    let v6_targets = if local.is_some_and(|a| a.is_ipv4()) {
        Vec::new()
    } else {
        let configured = std::env::var("AIRHAND_IPV6_REFLECTORS").unwrap_or_default();
        ipv6_reflectors(reflectors, &configured)
    };

    let sources = punch.sources();
    let v4 = sources.iter().copied().find(IpAddr::is_ipv4);
    let v6 = sources.iter().copied().find(IpAddr::is_ipv6);
    // Never mix mappings from different NICs when inferring a NAT type.
    let extra: Vec<_> = sources
        .iter()
        .copied()
        .filter(|&ip| Some(ip) != v4 && Some(ip) != v6)
        .filter_map(|ip| {
            let targets = if ip.is_ipv4() {
                &v4_targets
            } else {
                &v6_targets
            };
            Some((*targets.first()?, Some(ip)))
        })
        .collect();
    let (v4_results, v6_results, mappings) = tokio::join!(
        probe_list(punch, v4_targets.iter().map(|&target| (target, v4))),
        probe_list(punch, v6_targets.iter().map(|&target| (target, v6))),
        probe_list(punch, extra.iter().copied()),
    );
    let mut additional = Vec::new();
    for ((target, source), mapped) in extra.into_iter().zip(mappings) {
        tracing::info!(round, ?source, %target, ?mapped, "additional physical mapping");
        additional.extend(mapped);
    }
    if let Some(local) = local {
        additional.extend(
            sources
                .into_iter()
                .map(|ip| SocketAddr::new(ip, local.port())),
        );
    }

    for (family, targets, results) in [
        ("IPv4", &v4_targets, &v4_results),
        ("IPv6", &v6_targets, &v6_results),
    ] {
        let status = if results.iter().any(Option::is_some) {
            "mapped"
        } else if targets.is_empty() {
            "no compatible reflector"
        } else {
            "no reflector response"
        };
        if punch.uplink().is_some() {
            tracing::info!(
                round,
                family,
                ?local,
                signaling,
                status,
                targets = targets.len(),
                "physical NAT probe"
            );
        }
    }
    let v4_samples: Vec<(SocketAddr, SocketAddr)> = v4_targets
        .into_iter()
        .zip(v4_results)
        .filter_map(|(target, mapped)| mapped.map(|m| (target, m)))
        .collect();
    let v6_samples: Vec<(SocketAddr, SocketAddr)> = v6_targets
        .into_iter()
        .zip(v6_results)
        .filter_map(|(target, mapped)| mapped.map(|m| (target, m)))
        .collect();

    tracing::info!(
        round, path = if punch.uplink().is_some() { "physical_bypass" } else { "system" },
        ?local, signaling,
        v4 = ?v4_samples.first().map(|s| s.1),
        v6 = ?v6_samples.first().map(|s| s.1),
        "direct socket reflector observations"
    );
    let kind = if !v4_samples.is_empty() {
        classify_v4(&v4_samples, local)
    } else if !v6_samples.is_empty() {
        classify_v6(&v6_samples, local)
    } else {
        NatKind::Unknown
    };

    let pick = |samples: &[(SocketAddr, SocketAddr)], fb: Option<SocketAddr>| {
        let s = if matches!(kind, NatKind::SymmetricSeq(_)) {
            samples.last()
        } else {
            samples.first()
        };
        s.map(|(_, m)| *m).or(fb)
    };
    let observed_v4 = pick(&v4_samples, fallback_v4);
    let observed_v6 = pick(&v6_samples, fallback_v6);
    let primary_observed = if fallback.is_ipv6() {
        observed_v6.or(observed_v4).unwrap_or(fallback)
    } else {
        observed_v4.or(observed_v6).unwrap_or(fallback)
    };

    NatProfile {
        additional,
        kind,
        observed_v4,
        observed_v6,
        port_mapped,
        primary_observed,
    }
}

// Explicit Airhand UDP reflectors only. Generic STUN and DNS endpoints
// do not implement ReflexPacket. Keep the existing per-family probe limit.
fn ipv6_reflectors(base: &[SocketAddr], configured: &str) -> Vec<SocketAddr> {
    let mut targets = base.to_vec();
    targets.extend(configured.split(',').filter_map(|s| {
        let addr = s.trim().parse::<SocketAddr>().ok()?;
        super::is_global_unicast_ipv6(addr.ip()).then_some(addr)
    }));
    select_reflectors(&targets, false, MAX_V6_REFLECTORS)
}

fn select_reflectors(reflectors: &[SocketAddr], want_v4: bool, limit: usize) -> Vec<SocketAddr> {
    let mut seen_addrs = HashSet::new();
    let mut distinct_ips = HashSet::new();
    let mut preferred = Vec::new();
    let mut secondary = Vec::new();

    for &raw in reflectors {
        let addr = super::canonical(raw);
        if addr.port() == 0
            || addr.ip().is_loopback()
            || addr.is_ipv4() != want_v4
            || crate::bypass::is_fake_or_tun_ip(addr.ip())
            || !super::usable_ip(addr.ip())
        {
            continue;
        }
        if !seen_addrs.insert(addr) {
            continue;
        }
        if distinct_ips.insert(addr.ip()) {
            preferred.push(addr);
        } else {
            secondary.push(addr);
        }
    }

    preferred.extend(secondary);
    preferred.truncate(limit);
    preferred
}

fn valid_mapping(target: SocketAddr, mapped: SocketAddr) -> bool {
    target.is_ipv4() == mapped.is_ipv4()
        && mapped.port() != 0
        && !crate::bypass::is_fake_or_tun_ip(mapped.ip())
}

async fn probe_list(
    punch: &Punch,
    targets: impl Iterator<Item = (SocketAddr, Option<IpAddr>)>,
) -> Vec<Option<SocketAddr>> {
    let mut futs: Vec<Pin<Box<dyn Future<Output = Option<SocketAddr>> + Send>>> = targets
        .map(|(target, source)| {
            Box::pin(async move {
                let mapped = punch
                    .reflex_probe_from(target, REFLEX_TIMEOUT, source)
                    .await?;
                if !valid_mapping(target, mapped) {
                    tracing::warn!(%target, %mapped, "ignoring incompatible reflector mapping");
                    return None;
                }
                Some(mapped)
            }) as _
        })
        .collect();
    let mut results: Vec<Option<Option<SocketAddr>>> = vec![None; futs.len()];

    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (idx, fut) in futs.iter_mut().enumerate() {
            if results[idx].is_some() {
                continue;
            }
            match fut.as_mut().poll(cx) {
                Poll::Ready(val) => results[idx] = Some(val),
                Poll::Pending => pending = true,
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;

    results.into_iter().map(|r| r.flatten()).collect()
}

fn classify_v4(samples: &[(SocketAddr, SocketAddr)], local: Option<SocketAddr>) -> NatKind {
    if let Some(local_addr) = local
        && let IpAddr::V4(local_ip) = local_addr.ip()
        && super::is_routable_public_ipv4(local_ip)
        && samples.iter().all(|(_, mapped)| *mapped == local_addr)
    {
        return NatKind::Open;
    }

    if samples.len() < 2 {
        return NatKind::Unknown;
    }

    let first = samples[0].1;
    if samples.iter().all(|(_, mapped)| *mapped == first) {
        return NatKind::Cone;
    }

    if let Some(delta) = infer_sequential_delta(samples) {
        NatKind::SymmetricSeq(delta)
    } else {
        NatKind::SymmetricRand
    }
}

fn classify_v6(samples: &[(SocketAddr, SocketAddr)], local: Option<SocketAddr>) -> NatKind {
    if let Some(local_addr) = local
        && super::is_global_unicast_ipv6(local_addr.ip())
        && samples.iter().all(|(_, mapped)| *mapped == local_addr)
    {
        return NatKind::Open;
    }

    if samples.len() >= 2 {
        let first = samples[0].1;
        if samples.iter().all(|(_, mapped)| *mapped == first) {
            return NatKind::Cone;
        }
        if let Some(delta) = infer_sequential_delta(samples) {
            return NatKind::SymmetricSeq(delta);
        }
        return NatKind::SymmetricRand;
    }

    if let (Some(local_addr), Some((_, mapped))) = (local, samples.first())
        && mapped.port() == local_addr.port()
    {
        return NatKind::Cone;
    }

    NatKind::Unknown
}

fn infer_sequential_delta(samples: &[(SocketAddr, SocketAddr)]) -> Option<i32> {
    if samples.len() < 2 {
        return None;
    }

    let mut deltas = Vec::with_capacity(samples.len() - 1);
    for pair in samples.windows(2) {
        let a = i32::from(pair[0].1.port());
        let b = i32::from(pair[1].1.port());
        let d = b - a;
        if d == 0 || d.abs() > MAX_SEQ_DELTA {
            return None;
        }
        deltas.push(d);
    }

    let sign = deltas[0].signum();
    if deltas.iter().any(|&d| d.signum() != sign) {
        return None;
    }

    let min_d = *deltas.iter().min()?;
    let max_d = *deltas.iter().max()?;
    if max_d - min_d > 2 {
        return None;
    }

    deltas.sort_unstable();
    Some(deltas[deltas.len() / 2])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::net::Ipv4Addr;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};
    use airhand_proto::probe::ReflexPacket;
    use quinn::udp::Transmit;
    use quinn::{AsyncUdpSocket, UdpPoller};
    use tokio::sync::mpsc;

    #[derive(Debug)]
    struct MockPoller;

    impl UdpPoller for MockPoller {
        fn poll_writable(self: std::pin::Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    type Responder = Box<dyn Fn(SocketAddr, u64) -> SocketAddr + Send + Sync>;

    struct MockUdp {
        local: SocketAddr,
        rx: Mutex<mpsc::UnboundedReceiver<(SocketAddr, Vec<u8>)>>,
        tx: mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>,
        mapper: Arc<Mutex<Responder>>,
    }

    impl std::fmt::Debug for MockUdp {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("MockUdp").field("local", &self.local).finish()
        }
    }

    impl AsyncUdpSocket for MockUdp {
        fn create_io_poller(self: Arc<Self>) -> std::pin::Pin<Box<dyn UdpPoller>> {
            Box::pin(MockPoller)
        }

        fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
            if let Some(nonce) = ReflexPacket::decode_request(transmit.contents) {
                let mapped = (self.mapper.lock().unwrap())(transmit.destination, nonce);
                let resp = ReflexPacket::encode_response(nonce, mapped);
                let _ = self.tx.send((transmit.destination, resp.to_vec()));
            }
            Ok(())
        }

        fn poll_recv(
            &self,
            cx: &mut Context<'_>,
            bufs: &mut [io::IoSliceMut<'_>],
            meta: &mut [quinn::udp::RecvMeta],
        ) -> Poll<io::Result<usize>> {
            let mut rx = self.rx.lock().unwrap();
            match rx.poll_recv(cx) {
                Poll::Ready(Some((from, data))) => {
                    let n = data.len().min(bufs[0].len());
                    bufs[0][..n].copy_from_slice(&data[..n]);
                    meta[0] = quinn::udp::RecvMeta {
                        addr: from,
                        len: n,
                        stride: n,
                        ecn: None,
                        dst_ip: None,
                    };
                    Poll::Ready(Ok(1))
                }
                Poll::Ready(None) => Poll::Pending,
                Poll::Pending => Poll::Pending,
            }
        }

        fn local_addr(&self) -> io::Result<SocketAddr> {
            Ok(self.local)
        }
    }

    fn mock_punch(local: SocketAddr, mapper: Responder) -> (Punch, crate::tasks::OwnedTask<()>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let sock = Arc::new(MockUdp {
            local,
            rx: Mutex::new(rx),
            tx,
            mapper: Arc::new(Mutex::new(mapper)),
        });
        let (wrapped, punch) = super::super::socket::wrap_async(sock, None);
        let task = crate::tasks::OwnedTask(tokio::spawn(async move {
            let mut buf = [0u8; 256];
            loop {
                let res = std::future::poll_fn(|cx| {
                    let mut bufs = [io::IoSliceMut::new(&mut buf)];
                    let mut meta = [quinn::udp::RecvMeta {
                        addr: SocketAddr::from(([0, 0, 0, 0], 0)),
                        len: 0,
                        stride: 0,
                        ecn: None,
                        dst_ip: None,
                    }];
                    wrapped.poll_recv(cx, &mut bufs, &mut meta)
                })
                .await;
                if res.is_err() {
                    break;
                }
            }
        }));
        (punch, task)
    }

    #[tokio::test]
    async fn detects_cone_symmetric_seq_symmetric_rand_open_and_fallback() {
        let r1: SocketAddr = "198.51.100.1:443".parse().unwrap();
        let r2: SocketAddr = "198.51.100.2:443".parse().unwrap();
        let r3: SocketAddr = "198.51.100.3:443".parse().unwrap();
        let fallback: SocketAddr = "203.0.113.10:50000".parse().unwrap();

        // Cone NAT: same mapped address across all reflectors.
        let (cone_punch, _cone_task) = mock_punch(
            "0.0.0.0:40000".parse().unwrap(),
            Box::new(|_, _| "203.0.113.20:51111".parse().unwrap()),
        );
        let profile = probe_nat(&cone_punch, fallback, &[r1, r2, r3], None, 1).await;
        assert_eq!(profile.kind, NatKind::Cone);
        assert_eq!(profile.observed_v4, Some("203.0.113.20:51111".parse().unwrap()));

        // Sequential symmetric NAT (+2 stride).
        let seq_counter = Arc::new(Mutex::new(30000u16));
        let seq_counter_cb = Arc::clone(&seq_counter);
        let (seq_punch, _seq_task) = mock_punch(
            "0.0.0.0:40001".parse().unwrap(),
            Box::new(move |_, _| {
                let mut port = seq_counter_cb.lock().unwrap();
                *port += 2;
                SocketAddr::new(Ipv4Addr::new(203, 0, 113, 30).into(), *port)
            }),
        );
        let profile = probe_nat(&seq_punch, fallback, &[r1, r2, r3], None, 1).await;
        assert_eq!(profile.kind, NatKind::SymmetricSeq(2));

        // Random symmetric NAT (large inconsistent jumps).
        let idx = Arc::new(Mutex::new(0usize));
        let idx_cb = Arc::clone(&idx);
        let (rand_punch, _rand_task) = mock_punch(
            "0.0.0.0:40002".parse().unwrap(),
            Box::new(move |_, _| {
                let mut i = idx_cb.lock().unwrap();
                let ports = [41000, 52341, 19877];
                let p = ports[*i % ports.len()];
                *i += 1;
                SocketAddr::new(Ipv4Addr::new(203, 0, 113, 40).into(), p)
            }),
        );
        let profile = probe_nat(&rand_punch, fallback, &[r1, r2, r3], None, 1).await;
        assert_eq!(profile.kind, NatKind::SymmetricRand);

        // Open host with public local address matching all mapped samples.
        let public_local: SocketAddr = "198.51.100.99:45678".parse().unwrap();
        let (open_punch, _open_task) = mock_punch(
            public_local,
            Box::new(move |_, _| public_local),
        );
        let profile = probe_nat(&open_punch, public_local, &[r1, r2], None, 1).await;
        assert_eq!(profile.kind, NatKind::Open);

        // Fallback when only 1 reflector or no reflectors respond.
        let (unknown_punch, _unknown_task) = mock_punch(
            "0.0.0.0:40003".parse().unwrap(),
            Box::new(|_, _| "203.0.113.50:55555".parse().unwrap()),
        );
        let alt = probe_socket(&unknown_punch, fallback, &[], None, false, 1).await;
        assert!(alt.observed_v4.is_none() && alt.observed_v6.is_none());
        let profile = probe_nat(&unknown_punch, fallback, &[], None, 1).await;
        assert_eq!(profile.kind, NatKind::Unknown);
        assert_eq!(profile.primary_observed, fallback);
    }

    #[test]
    fn explicit_v6_reflectors_replace_benchmark_targets_and_respect_limit() {
        let fake = "[2001:2::6]:4433".parse().unwrap();
        let valid: SocketAddr = "[240e::1]:4433".parse().unwrap();
        assert!(ipv6_reflectors(&[fake], "").is_empty());
        assert_eq!(ipv6_reflectors(&[fake], "bad,[::1]:42,[2001:2::6]:1234, [240e::1]:4433"), [valid]);
        assert_eq!(ipv6_reflectors(&[valid], "[240e::1]:4433,[240e::2]:4433,[240e::3]:4433").len(), MAX_V6_REFLECTORS);
    }

    #[test]
    fn ipv4_proxy_exit_is_not_an_ipv6_mapping() {
        let v6 = "[240e::1]:4433".parse().unwrap();
        let v4 = "203.0.113.1:1024".parse().unwrap();
        assert!(!valid_mapping(v6, v4));
        assert!(!valid_mapping(v4, v6));
        assert!(valid_mapping(v6, v6));
        assert!(valid_mapping(v4, v4));
    }

    #[test]
    fn nat_kind_wire_roundtrip() {
        for kind in [
            NatKind::Unknown,
            NatKind::Open,
            NatKind::Cone,
            NatKind::SymmetricSeq(-3),
            NatKind::SymmetricRand,
        ] {
            let profile = NatProfile {
                kind,
                additional: Vec::new(),
                observed_v4: None,
                observed_v6: None,
                port_mapped: None,
                primary_observed: "203.0.113.1:1000".parse().unwrap(),
            };
            let wire = profile.to_wire();
            assert_eq!(NatKind::from_wire(wire), kind);
        }
    }
}
