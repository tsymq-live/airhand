mod birthday;
pub mod controller;
pub mod hint;
pub mod host;
mod interfaces;
mod nat;
mod recovery;
#[cfg(test)]
mod nat_tests;
pub(crate) mod portmap;
pub mod punch;
pub mod select;
pub(crate) mod socket;
pub(crate) mod tls;

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use airhand_proto::session::MAX_DIRECT_ADDRS;
use quinn::{Connection, Endpoint};

/// Host preference captured once when a session is admitted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostRoute {
    #[default]
    Auto,
    PreferDirect,
    RelayOnly,
}

static HOST_ROUTE: std::sync::RwLock<HostRoute> = std::sync::RwLock::new(HostRoute::Auto);

pub fn set_host_route(route: HostRoute) {
    *HOST_ROUTE.write().unwrap_or_else(|e| e.into_inner()) = route;
}

pub(crate) fn host_route() -> HostRoute {
    *HOST_ROUTE.read().unwrap_or_else(|e| e.into_inner())
}

pub use crate::lanes::Via;
pub use crate::paths::Paths;
pub use hint::{DirectPathHint, DirectPathStore, FileDirectPathStore, MemoryDirectPathStore};
pub use host::{DirectHub, HostLink};
use nat::NatProfile;
pub use socket::Punch;
pub(crate) use socket::bind;

const PUBLIC_V4: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), 53);
const PUBLIC_V6: SocketAddr = SocketAddr::new(
    IpAddr::V6(Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111)),
    53,
);

pub(crate) async fn candidates(
    endpoint: &Endpoint,
    relay: &Connection,
    nat: &NatProfile,
    round: u32,
    uplink: Option<&crate::bypass::PhysicalUplink>,
) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    let local = endpoint.local_addr().ok().map(canonical);
    let can_use = |a: SocketAddr| {
        a.port() != 0
            && usable_ip(a.ip())
            && local.is_none_or(|l| {
                if cfg!(windows) && uplink.is_some() && !l.ip().is_unspecified() {
                    a.is_ipv4() == l.is_ipv4()
                } else {
                    a.is_ipv4() || l.is_ipv6()
                }
            })
    };
    let mut push_unique = |a: SocketAddr| {
        let a = canonical(a);
        if can_use(a) && !out.contains(&a) {
            out.push(a);
        }
    };

    if let Some(mapped) = nat.port_mapped {
        push_unique(mapped);
    }
    if let Some(v6) = nat.observed_v6 {
        push_unique(v6);
    }
    if let Some(v4) = nat.observed_v4 {
        push_unique(v4);
    }

    let Some(local) = local else {
        limit_candidates(&mut out);
        return out;
    };
    if !nat.additional.is_empty() {
        // Windows reports exactly the sources bound on this endpoint's port.
        for &addr in &nat.additional {
            push_unique(addr);
        }
        limit_candidates(&mut out);
        return out;
    }
    for to in [PUBLIC_V6, canonical(relay.remote_address()), PUBLIC_V4] {
        if to.is_ipv6() && local.is_ipv4() {
            continue;
        }
        if let Some(ip) = route_ip_for(to, uplink) {
            push_unique(SocketAddr::new(ip, local.port()));
        }
    }
    if let Some(up) = uplink {
        if local.is_ipv6()
            && let Some(v6) = up.v6_ip
        {
            push_unique(SocketAddr::new(IpAddr::V6(v6), local.port()));
        }
        if let Some(v4) = up.v4_ip {
            push_unique(SocketAddr::new(IpAddr::V4(v4), local.port()));
        }
    }
    limit_candidates(&mut out);
    if !cfg!(windows) || uplink.is_none() {
        interfaces::add(&mut out, local, round).await;
    }
    out
}

fn route_ip_for(
    to: SocketAddr,
    uplink: Option<&crate::bypass::PhysicalUplink>,
) -> Option<IpAddr> {
    let Some(up) = uplink else {
        return route_ip(to);
    };
    let s = crate::udp::bind_on_uplink_single(to, up).ok()?;
    s.connect(to).ok()?;
    let ip = s.local_addr().ok()?.ip().to_canonical();
    usable_ip(ip).then_some(ip)
}

fn route_ip(to: SocketAddr) -> Option<IpAddr> {
    let bind: SocketAddr = if to.is_ipv4() {
        (Ipv4Addr::UNSPECIFIED, 0).into()
    } else {
        (Ipv6Addr::UNSPECIFIED, 0).into()
    };
    let s = std::net::UdpSocket::bind(bind).ok()?;
    s.connect(to).ok()?;
    let ip = s.local_addr().ok()?.ip().to_canonical();
    usable_ip(ip).then_some(ip)
}

pub(crate) fn merge_candidates(
    primary: Vec<SocketAddr>,
    alt: Vec<SocketAddr>,
) -> Vec<SocketAddr> {
    let mut out = Vec::with_capacity((primary.len() + alt.len()).min(MAX_DIRECT_ADDRS));
    let mut p_iter = primary.into_iter();
    let mut a_iter = alt.into_iter();
    loop {
        let p = p_iter.next();
        let a = a_iter.next();
        if p.is_none() && a.is_none() {
            break;
        }
        for raw in p.into_iter().chain(a) {
            let addr = canonical(raw);
            if addr.port() != 0 && usable_ip(addr.ip()) && !out.contains(&addr) {
                out.push(addr);
            }
        }
    }
    limit_candidates(&mut out);
    out
}

// Keep the original priority order unless truncation would remove an entire
// address family. In that case reserve the last slot for its first candidate.
fn limit_candidates(out: &mut Vec<SocketAddr>) {
    if out.len() <= MAX_DIRECT_ADDRS {
        return;
    }
    let v4 = out[0].is_ipv4();
    if out[..MAX_DIRECT_ADDRS].iter().all(|a| a.is_ipv4() == v4)
        && let Some(other) = out[MAX_DIRECT_ADDRS..].iter().copied().find(|a| a.is_ipv4() != v4)
    {
        out[MAX_DIRECT_ADDRS - 1] = other;
    }
    out.truncate(MAX_DIRECT_ADDRS);
}

pub(crate) fn usable_ip(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    if crate::bypass::is_fake_or_tun_ip(ip) {
        return false;
    }
    match ip {
        IpAddr::V4(ip) => {
            let [a, ..] = ip.octets();
            !(ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_broadcast()
                || a == 0
                || a >= 240)
        }
        IpAddr::V6(ip) => !(ip.is_unspecified() || ip.is_multicast() || ip.is_unicast_link_local()),
    }
}

pub(crate) fn is_global_unicast_ipv6(ip: IpAddr) -> bool {
    let IpAddr::V6(v6) = ip else {
        return false;
    };
    !(crate::bypass::is_tun_v6(v6)
        || v6.is_unspecified()
        || v6.is_loopback()
        || v6.is_multicast()
        || v6.is_unicast_link_local()
        || v6.is_unique_local()
        || v6.to_ipv4_mapped().is_some())
        && (v6.segments()[0] & 0xe000) == 0x2000
}

pub(crate) fn is_tunnel_transition_ipv6(ip: IpAddr) -> bool {
    let IpAddr::V6(v6) = ip else {
        return false;
    };
    let seg = v6.segments();
    // Teredo (2001:0000::/32) and 6to4 (2002::/16)
    (seg[0] == 0x2001 && seg[1] == 0x0000) || seg[0] == 0x2002
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum NetworkBucket {
    V4(Ipv4Addr),
    V6Prefix([u16; 4]),
    V6Full(Ipv6Addr),
}

pub(crate) fn network_bucket(ip: IpAddr) -> NetworkBucket {
    let ip = ip.to_canonical();
    match ip {
        IpAddr::V4(v4) => NetworkBucket::V4(v4),
        IpAddr::V6(v6) => {
            if is_global_unicast_ipv6(ip) && !is_tunnel_transition_ipv6(ip) {
                let seg = v6.segments();
                NetworkBucket::V6Prefix([seg[0], seg[1], seg[2], seg[3]])
            } else {
                NetworkBucket::V6Full(v6)
            }
        }
    }
}

pub(crate) fn same_network_endpoint(a: IpAddr, b: IpAddr) -> bool {
    network_bucket(a) == network_bucket(b)
}

fn is_cgnat_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 100 && (64..=127).contains(&b)
}

fn is_fake_ip_v4(ip: Ipv4Addr) -> bool {
    crate::bypass::is_fake_ip_v4(ip)
}

pub(crate) fn is_routable_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let is_ietf_protocol = a == 192 && b == 0 && c == 0;
    usable_ip(IpAddr::V4(ip))
        && !is_local_or_private(IpAddr::V4(ip))
        && !ip.is_loopback()
        && !is_ietf_protocol
}

pub(crate) fn is_local_or_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private() || v4.is_link_local() || is_cgnat_ipv4(v4) || is_fake_ip_v4(v4)
        }
        IpAddr::V6(v6) => {
            v6.is_unique_local() || v6.is_unicast_link_local() || crate::bypass::is_tun_v6(v6)
        }
    }
}

pub(crate) fn canonical(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(a.ip().to_canonical(), a.port())
}

pub(crate) fn distinct_public_v4_targets(ordered: &[SocketAddr], max: usize) -> Vec<SocketAddr> {
    let mut seen_ips: HashSet<Ipv4Addr> = HashSet::new();
    let mut out = Vec::with_capacity(max);
    for &raw in ordered {
        if out.len() >= max {
            break;
        }
        let addr = canonical(raw);
        if addr.port() == 0 {
            continue;
        }
        if let IpAddr::V4(v4) = addr.ip()
            && is_routable_public_ipv4(v4)
            && seen_ips.insert(v4)
        {
            out.push(addr);
        }
    }
    out
}

pub(crate) fn usable(theirs: &[SocketAddr], endpoint: &Endpoint) -> Vec<SocketAddr> {
    let Ok(local) = endpoint.local_addr() else {
        return Vec::new();
    };
    usable_for_local(theirs, local)
}

pub(crate) fn usable_for_local(theirs: &[SocketAddr], local: SocketAddr) -> Vec<SocketAddr> {
    let mut seen = HashSet::new();
    theirs
        .iter()
        .take(MAX_DIRECT_ADDRS)
        .map(|a| canonical(*a))
        .filter(|a| (a.is_ipv4() || local.is_ipv6()) && a.port() != 0)
        .filter(|a| usable_ip(a.ip()))
        .filter(|a| seen.insert(*a))
        .collect()
}

pub(crate) fn is_same_lan(candidate: SocketAddr, local_addrs: &[SocketAddr]) -> bool {
    let cand_ip = canonical(candidate).ip();
    for local in local_addrs {
        let local_ip = canonical(*local).ip();
        match (cand_ip, local_ip) {
            (IpAddr::V4(a), IpAddr::V4(b)) => {
                if a.is_private() && b.is_private() && a.octets()[..3] == b.octets()[..3] {
                    return true;
                }
            }
            (IpAddr::V6(a), IpAddr::V6(b)) => {
                let both_ula = a.is_unique_local() && b.is_unique_local();
                let both_gua =
                    is_global_unicast_ipv6(IpAddr::V6(a)) && is_global_unicast_ipv6(IpAddr::V6(b));
                if (both_ula || both_gua) && a.segments()[..4] == b.segments()[..4] {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn candidate_tier(addr: SocketAddr, local_addrs: &[SocketAddr]) -> u8 {
    if is_same_lan(addr, local_addrs) {
        0
    } else {
        match addr.ip() {
            IpAddr::V6(v6) if is_tunnel_transition_ipv6(IpAddr::V6(v6)) => 4,
            IpAddr::V6(v6) if is_global_unicast_ipv6(IpAddr::V6(v6)) => 1,
            IpAddr::V4(v4) if is_routable_public_ipv4(v4) => 2,
            IpAddr::V4(v4) if v4.is_private() => 3,
            IpAddr::V6(v6) if v6.is_unique_local() => 3,
            IpAddr::V4(v4) if is_cgnat_ipv4(v4) => 4,
            _ => 5,
        }
    }
}

pub(crate) fn hint_match_rank(
    addr: SocketAddr,
    local_addrs: &[SocketAddr],
    hint: &DirectPathHint,
) -> u8 {
    let addr = canonical(addr);
    let hint_addr = canonical(hint.peer_addr);
    if addr == hint_addr {
        0
    } else if same_network_endpoint(addr.ip(), hint_addr.ip()) {
        1
    } else if addr.is_ipv4() == hint_addr.is_ipv4()
        && candidate_tier(addr, local_addrs) == candidate_tier(hint_addr, local_addrs)
    {
        2
    } else {
        3
    }
}

pub(crate) fn is_hint_priority_addr(
    addr: SocketAddr,
    local_addrs: &[SocketAddr],
    hint: Option<&DirectPathHint>,
) -> bool {
    hint.is_some_and(|h| hint_match_rank(addr, local_addrs, h) <= 1)
}

#[cfg(test)]
pub(crate) fn order_peer_candidates(
    theirs: &[SocketAddr],
    local_addrs: &[SocketAddr],
) -> Vec<SocketAddr> {
    order_peer_candidates_with_hint(theirs, local_addrs, None)
}

pub(crate) fn order_peer_candidates_with_hint(
    theirs: &[SocketAddr],
    local_addrs: &[SocketAddr],
    hint: Option<&DirectPathHint>,
) -> Vec<SocketAddr> {
    let mut keyed: Vec<(u8, u8, usize, SocketAddr)> = theirs
        .iter()
        .enumerate()
        .map(|(idx, &raw)| {
            let addr = canonical(raw);
            let tier = candidate_tier(addr, local_addrs);
            let hrank = hint.map_or(0, |h| hint_match_rank(addr, local_addrs, h));
            (hrank, tier, idx, addr)
        })
        .collect();
    keyed.sort_unstable_by_key(|&(hrank, tier, idx, _)| (hrank, tier, idx));
    keyed.into_iter().map(|(_, _, _, addr)| addr).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapped_addresses_are_canonical() {
        let mapped: SocketAddr = "[::ffff:203.0.113.9]:5000".parse().unwrap();
        assert_eq!(canonical(mapped), "203.0.113.9:5000".parse().unwrap());
        let v6: SocketAddr = "[2001:db8::1]:5000".parse().unwrap();
        assert_eq!(canonical(v6), v6);
    }

    #[test]
    fn usable_deduplicates_non_consecutive_entries() {
        let local: SocketAddr = "[::]:5000".parse().unwrap();
        let a: SocketAddr = "203.0.113.1:5000".parse().unwrap();
        let b: SocketAddr = "192.168.1.5:5000".parse().unwrap();
        let a_mapped: SocketAddr = "[::ffff:203.0.113.1]:5000".parse().unwrap();
        let out = usable_for_local(&[a, b, a_mapped], local);
        assert_eq!(out, vec![a, b]);
    }

    #[test]
    fn order_peer_candidates_prefers_same_lan_then_gua_v6_then_public_v4() {
        let locals: Vec<SocketAddr> = vec![
            "192.168.50.10:4000".parse().unwrap(),
            "[2001:db8:1:2::10]:4000".parse().unwrap(),
        ];
        let theirs: Vec<SocketAddr> = vec![
            "198.18.0.2:5000".parse().unwrap(),
            "100.64.5.5:5000".parse().unwrap(),
            "10.0.0.9:5000".parse().unwrap(),
            "203.0.113.40:5000".parse().unwrap(),
            "[2001:db8:99:1::2]:5000".parse().unwrap(),
            "192.168.50.25:5000".parse().unwrap(),
        ];
        let ordered = order_peer_candidates(&theirs, &locals);
        assert_eq!(ordered[0], "192.168.50.25:5000".parse().unwrap());
        assert_eq!(ordered[1], "[2001:db8:99:1::2]:5000".parse().unwrap());
        assert_eq!(ordered[2], "203.0.113.40:5000".parse().unwrap());
        assert_eq!(ordered[3], "10.0.0.9:5000".parse().unwrap());
        assert_eq!(ordered[4], "100.64.5.5:5000".parse().unwrap());
        assert_eq!(ordered[5], "198.18.0.2:5000".parse().unwrap());
    }

    #[test]
    fn merge_candidates_interleaves_without_starving_alt() {
        let primary: Vec<SocketAddr> = (1..=18)
            .map(|i| format!("[240e:369:811f::{i}]:50635").parse().unwrap())
            .collect();
        let alt: Vec<SocketAddr> = vec![
            "27.26.229.77:50636".parse().unwrap(),
            "[240e:369:811f::100]:50636".parse().unwrap(),
            "192.168.2.196:50636".parse().unwrap(),
        ];
        let merged = merge_candidates(primary, alt.clone());
        assert_eq!(merged.len(), MAX_DIRECT_ADDRS);
        for a in &alt {
            assert!(merged.contains(a), "alt candidate {a} was starved");
        }
        assert_eq!(merged[1], alt[0]);
        assert_eq!(merged[3], alt[1]);
        assert_eq!(merged[5], alt[2]);
    }

    #[test]
    fn usable_for_local_retains_ipv6_when_merged_with_alt_dual_stack() {
        let v4_primary: SocketAddr = "0.0.0.0:49433".parse().unwrap();
        let v6_alt: SocketAddr = "[::]:49223".parse().unwrap();
        let peer_addrs: Vec<SocketAddr> = vec![
            "116.207.111.111:21305".parse().unwrap(),
            "[240e:36a:8320:1f00::1]:49223".parse().unwrap(),
        ];
        let mut combined = usable_for_local(&peer_addrs, v4_primary);
        assert_eq!(combined, vec!["116.207.111.111:21305".parse().unwrap()]);
        for a in usable_for_local(&peer_addrs, v6_alt) {
            if !combined.contains(&a) {
                combined.push(a);
            }
        }
        assert_eq!(
            combined,
            vec![
                "116.207.111.111:21305".parse().unwrap(),
                "[240e:36a:8320:1f00::1]:49223".parse().unwrap(),
            ]
        );
    }

    #[test]
    fn order_peer_candidates_deprioritizes_teredo_and_6to4() {
        let locals: Vec<SocketAddr> = vec![
            "192.168.1.10:4000".parse().unwrap(),
            "[240e:369:811f::10]:4000".parse().unwrap(),
        ];
        let theirs: Vec<SocketAddr> = vec![
            "[2001:0:14c9:d502:2401:1ac:b7ed:ad69]:5000".parse().unwrap(),
            "[2002:cb00:7101::1]:5000".parse().unwrap(),
            "203.0.113.40:5000".parse().unwrap(),
            "[240e:36a:8320:1f00::1]:5000".parse().unwrap(),
        ];
        let ordered = order_peer_candidates(&theirs, &locals);
        assert_eq!(
            ordered[0],
            "[240e:36a:8320:1f00::1]:5000".parse().unwrap()
        );
        assert_eq!(ordered[1], "203.0.113.40:5000".parse().unwrap());
        assert!(ordered[2..].contains(&"[2001:0:14c9:d502:2401:1ac:b7ed:ad69]:5000".parse().unwrap()));
        assert!(ordered[2..].contains(&"[2002:cb00:7101::1]:5000".parse().unwrap()));
    }

    #[test]
    fn same_network_endpoint_groups_ipv6_privacy_addresses_by_prefix() {
        let a: IpAddr = "240e:36a:8320:1f00:427:7a19:cd46:2711".parse().unwrap();
        let b: IpAddr = "240e:36a:8320:1f00:d0f:481e:927b:e65".parse().unwrap();
        let other_prefix: IpAddr = "240e:36a:8320:2000::1".parse().unwrap();
        let v4: IpAddr = "116.207.111.111".parse().unwrap();
        let teredo_a: IpAddr = "2001:0:14c9:d502:2401:1ac:b7ed:ad69".parse().unwrap();
        let teredo_b: IpAddr = "2001:0:14c9:d502::2".parse().unwrap();

        assert!(same_network_endpoint(a, b));
        assert!(!same_network_endpoint(a, other_prefix));
        assert!(!same_network_endpoint(a, v4));
        assert!(!same_network_endpoint(teredo_a, teredo_b));
    }

    #[test]
    fn distinct_public_v4_targets_collects_all_public_v4s_deduped_by_ip() {
        let ordered: Vec<SocketAddr> = vec![
            "[240e:36a:8320:1f00::1]:5000".parse().unwrap(),
            "192.168.1.10:5000".parse().unwrap(),
            "100.64.0.5:5000".parse().unwrap(),
            "198.18.0.2:5000".parse().unwrap(),
            "116.207.111.111:0".parse().unwrap(),
            "116.207.111.111:24695".parse().unwrap(),
            "116.207.111.111:24483".parse().unwrap(),
            "111.91.17.91:10768".parse().unwrap(),
            "[::ffff:27.26.229.77]:11479".parse().unwrap(),
            "203.0.113.99:9000".parse().unwrap(),
        ];
        assert_eq!(
            distinct_public_v4_targets(&ordered, 3),
            vec![
                "116.207.111.111:24695".parse().unwrap(),
                "111.91.17.91:10768".parse().unwrap(),
                "27.26.229.77:11479".parse().unwrap(),
            ]
        );
    }

    #[test]
    fn order_peer_candidates_with_hint_prioritizes_exact_then_same_endpoint_then_family() {
        let locals: Vec<SocketAddr> = vec![
            "192.168.1.10:4000".parse().unwrap(),
            "[240e:369:811f::10]:4000".parse().unwrap(),
        ];
        let theirs: Vec<SocketAddr> = vec![
            "[240e:36a:8320:1f00:d0f:481e:927b:e65]:51768".parse().unwrap(),
            "111.91.17.91:10768".parse().unwrap(),
            "116.207.111.111:24483".parse().unwrap(),
            "116.207.111.111:24695".parse().unwrap(),
            "203.0.113.55:9000".parse().unwrap(),
        ];
        let hint = DirectPathHint::new(
            crate::paths::PathKind::PhysicalBypass,
            "116.207.111.111:24695".parse().unwrap(),
            "quic_direct",
            15.0,
        );
        let ordered = order_peer_candidates_with_hint(&theirs, &locals, Some(&hint));
        assert_eq!(ordered.len(), theirs.len());
        assert_eq!(ordered[0], "116.207.111.111:24695".parse().unwrap());
        assert_eq!(ordered[1], "116.207.111.111:24483".parse().unwrap());
        assert_eq!(ordered[2], "111.91.17.91:10768".parse().unwrap());
        assert_eq!(ordered[3], "203.0.113.55:9000".parse().unwrap());
        assert_eq!(
            ordered[4],
            "[240e:36a:8320:1f00:d0f:481e:927b:e65]:51768".parse().unwrap()
        );
    }
}
