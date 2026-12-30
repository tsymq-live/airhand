use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use airhand_proto::session::MAX_DIRECT_ADDRS;
use if_addrs::Interface;
use tracing::debug;

pub(super) async fn add(out: &mut Vec<SocketAddr>, local: SocketAddr, round: u32) {
    let interfaces = tokio::task::spawn_blocking(if_addrs::get_if_addrs)
        .await
        .map_err(std::io::Error::other)
        .and_then(|r| r);
    match interfaces {
        Ok(interfaces) => append(out, local, round, &interfaces),
        Err(e) => debug!(%e, "couldn't enumerate network interfaces for the direct path"),
    }
}

fn is_benchmark_or_fake_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            a == 198 && (b == 18 || b == 19)
        }
        IpAddr::V6(_) => false,
    }
}

fn is_cgnat_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 100 && (64..=127).contains(&b)
}

fn is_apipa_or_link_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_unicast_link_local(),
    }
}

pub(super) fn is_virtual_iface_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("docker")
        || n.starts_with("veth")
        || n.starts_with("br-")
        || n.starts_with("virbr")
        || n.starts_with("vmnet")
        || n.starts_with("vboxnet")
        || n.starts_with("vethernet")
        || n.starts_with("cni")
        || n.starts_with("flannel")
        || n.starts_with("calico")
        || n.starts_with("cilium")
        || n.starts_with("podman")
        || n.starts_with("nerdctl")
        || n.contains("vethernet")
        || n.contains("hyper-v")
        || n.contains("wsl")
        || n.contains("vmware")
        || n.contains("virtualbox")
}

fn is_vpn_iface_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("utun")
        || n.starts_with("tun")
        || n.starts_with("tap")
        || n.starts_with("wg")
        || n.starts_with("tailscale")
        || n.starts_with("zt")
        || n.contains("wireguard")
        || n.contains("openvpn")
        || n.contains("clash")
        || n.contains("mihomo")
}

const MAX_V6_PER_PREFIX_PER_IFACE: usize = 2;

fn candidate_tier(iface: &Interface, ip: IpAddr) -> u8 {
    if is_benchmark_or_fake_ip(ip)
        || is_apipa_or_link_local(ip)
        || is_virtual_iface_name(&iface.name)
        || super::is_tunnel_transition_ipv6(ip)
    {
        return 3;
    }
    if iface.is_p2p()
        || is_vpn_iface_name(&iface.name)
        || matches!(ip, IpAddr::V4(v4) if is_cgnat_ipv4(v4))
    {
        return 2;
    }
    if super::is_global_unicast_ipv6(ip) {
        return 0;
    }
    1
}

fn append(out: &mut Vec<SocketAddr>, local: SocketAddr, round: u32, interfaces: &[Interface]) {
    // OrbStack 的 IPv4 网段可变，按同名活动网桥的 IPv6 前缀识别双栈地址。
    let orb_bridges: BTreeSet<_> = interfaces.iter()
        .filter(|i| i.is_oper_up() && i.name.starts_with("bridge")
            && matches!(i.ip(), IpAddr::V6(ip) if ip.segments()[..3] == [0xfd07, 0xb51a, 0xcc66]))
        .map(|i| &i.name)
        .collect();
    let mut by_interface: BTreeMap<_, BTreeSet<(u8, SocketAddr)>> = BTreeMap::new();
    for iface in interfaces.iter().filter(|i| i.is_oper_up()) {
        let ip = iface.ip().to_canonical();
        if ip.is_loopback() || !super::usable_ip(ip) || (ip.is_ipv6() && local.is_ipv4()) {
            continue;
        }
        let tier = if orb_bridges.contains(&iface.name) {
            3
        } else {
            candidate_tier(iface, ip)
        };
        by_interface
            .entry((iface.is_p2p(), &iface.name))
            .or_default()
            .insert((tier, SocketAddr::new(ip, local.port())));
    }

    let mut seen: BTreeSet<_> = out.iter().copied().collect();
    let mut existing_v6_prefixes: BTreeMap<[u16; 4], usize> = BTreeMap::new();
    for addr in &seen {
        if let IpAddr::V6(v6) = addr.ip()
            && super::is_global_unicast_ipv6(IpAddr::V6(v6))
            && !super::is_tunnel_transition_ipv6(IpAddr::V6(v6))
        {
            let seg = v6.segments();
            *existing_v6_prefixes
                .entry([seg[0], seg[1], seg[2], seg[3]])
                .or_insert(0) += 1;
        }
    }

    let mut extra = Vec::new();
    for ((point_to_point, _), addrs) in by_interface {
        let mut v6_prefix_counts: BTreeMap<[u16; 4], usize> = BTreeMap::new();
        let mut ordinal = 0usize;
        for (tier, addr) in addrs {
            if !seen.insert(addr) {
                continue;
            }
            if let IpAddr::V6(v6) = addr.ip()
                && super::is_global_unicast_ipv6(IpAddr::V6(v6))
                && !super::is_tunnel_transition_ipv6(IpAddr::V6(v6))
            {
                let seg = v6.segments();
                let prefix = [seg[0], seg[1], seg[2], seg[3]];
                let count = v6_prefix_counts
                    .entry(prefix)
                    .or_insert_with(|| existing_v6_prefixes.get(&prefix).copied().unwrap_or(0));
                if *count >= MAX_V6_PER_PREFIX_PER_IFACE {
                    continue;
                }
                *count += 1;
            }
            extra.push((tier, ordinal, point_to_point, addr));
            ordinal += 1;
        }
    }
    extra.sort_unstable();

    let room = MAX_DIRECT_ADDRS.saturating_sub(out.len());
    if room == 0 {
        return;
    }
    if extra.len() > room {
        let skip = u64::from(round.saturating_sub(1)) * room as u64 % extra.len() as u64;
        extra.rotate_left(skip as usize);
        // 保留本轮候选集合及后续双栈保底，跨过末尾时将虚拟网卡排回末位。
        extra[..room].sort_by_key(|&(tier, ..)| tier == 3);
    }
    out.extend(extra.into_iter().map(|(_, _, _, addr)| addr));
    super::limit_candidates(out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use if_addrs::{IfAddr, IfOperStatus, Ifv4Addr, Ifv6Addr};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    fn iface(name: &str, ip: &str) -> Interface {
        let addr = match ip.parse().unwrap() {
            IpAddr::V4(ip) => IfAddr::V4(Ifv4Addr {
                ip,
                netmask: Ipv4Addr::UNSPECIFIED,
                prefixlen: 0,
                broadcast: None,
            }),
            IpAddr::V6(ip) => IfAddr::V6(Ifv6Addr {
                ip,
                netmask: Ipv6Addr::UNSPECIFIED,
                prefixlen: 0,
                broadcast: None,
            }),
        };
        Interface {
            name: name.to_owned(),
            addr,
            index: None,
            oper_status: IfOperStatus::Up,
            is_p2p: false,
            #[cfg(windows)]
            adapter_name: name.to_owned(),
        }
    }

    #[test]
    fn a_vpn_default_route_still_offers_the_other_lan_interfaces() {
        let observed = "203.0.113.10:43000".parse().unwrap();
        let vpn = "10.8.0.2:5000".parse().unwrap();
        let mut out = vec![observed, vpn];
        let mut tunnel = iface("vpn", "10.8.0.2");
        tunnel.is_p2p = true;
        let interfaces = [
            tunnel,
            iface("ethernet", "192.168.50.4"),
            iface("ethernet", "::ffff:192.168.50.4"),
            iface("wifi", "fd00::4"),
            iface("wan", "203.0.113.10"),
        ];
        append(&mut out, "[::]:5000".parse().unwrap(), 1, &interfaces);
        assert_eq!(out[..2], [observed, vpn]);
        assert_eq!(out.len(), 5);
        for a in ["192.168.50.4:5000", "[fd00::4]:5000", "203.0.113.10:5000"] {
            assert!(out.contains(&a.parse().unwrap()));
        }
    }

    #[test]
    fn filters_inactive_interfaces_and_unusable_addresses_for_the_socket() {
        let mut down = iface("offline", "192.168.1.4");
        down.oper_status = IfOperStatus::Down;
        let mut interfaces = vec![down];
        for ip in [
            "0.0.0.0",
            "127.0.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "ff02::1",
            "fe80::1",
            "169.254.1.2",
            "fd00::2",
        ] {
            interfaces.push(iface("ethernet", ip));
        }
        let mut out = Vec::new();
        append(&mut out, "0.0.0.0:5000".parse().unwrap(), 1, &interfaces);
        let v4 = "169.254.1.2:5000".parse().unwrap();
        assert_eq!(out, [v4]);
        out.clear();
        append(&mut out, "[::]:5000".parse().unwrap(), 1, &interfaces);
        assert_eq!(out, ["[fd00::2]:5000".parse().unwrap(), v4]);
    }

    #[test]
    fn retries_rotate_overflow_without_filling_the_first_offer_with_aliases() {
        let mut interfaces: Vec<_> = (1..=20)
            .map(|n| iface("virtual", &format!("10.0.0.{n}")))
            .collect();
        let lan = "192.168.1.4:5000".parse().unwrap();
        interfaces.push(iface("ethernet", "192.168.1.4"));
        let observed = "203.0.113.7:45000".parse().unwrap();
        let route = "10.8.0.1:5000".parse().unwrap();
        let mut offered = BTreeSet::new();
        for round in 1..=3 {
            let mut out = vec![observed, route];
            append(&mut out, "[::]:5000".parse().unwrap(), round, &interfaces);
            assert_eq!(out.len(), MAX_DIRECT_ADDRS);
            assert_eq!(out[..2], [observed, route]);
            if round == 1 {
                assert!(out.contains(&lan));
            }
            offered.extend(out);
            interfaces.reverse();
        }
        assert_eq!(offered.len(), interfaces.len() + 2);
    }

    #[test]
    fn orbstack_dual_stack_follows_tunnel_even_when_listing_ipv4_only() {
        let interfaces = [
            iface("bridge100", "192.168.1.1"),
            iface("bridge100", "fd07:b51a:cc66::1"),
            iface("bridge0", "192.168.5.8"),
            iface("wg0", "10.1.0.5"),
        ];
        for local in ["0.0.0.0:5000", "[::]:5000"] {
            let mut out = Vec::new();
            append(&mut out, local.parse().unwrap(), 1, &interfaces);
            assert_eq!(out[0].ip(), "192.168.5.8".parse::<IpAddr>().unwrap());
            assert_eq!(out[1].ip(), "10.1.0.5".parse::<IpAddr>().unwrap());
            assert_eq!(out[2].ip(), "192.168.1.1".parse::<IpAddr>().unwrap());
            assert_eq!(out.len(), if local.starts_with('[') { 4 } else { 3 });
        }
    }

    #[test]
    fn deprioritizes_virtual_adapters_and_excludes_fake_ip_tun_ranges() {
        let mut vpn = iface("wg0", "10.200.0.2");
        vpn.is_p2p = true;
        let interfaces = [
            iface("docker0", "172.17.0.1"),
            iface("veth1234", "172.18.0.2"),
            iface("vmnet8", "192.168.152.1"),
            iface("Clash", "198.18.0.5"),
            iface("Clash", "fdfe:dcba:9876::1"),
            iface("eth1", "169.254.12.34"),
            vpn,
            iface("tailscale0", "100.64.10.2"),
            iface("eth0", "192.168.1.20"),
            iface("eth0", "2001:db8:85a3::8a2e"),
        ];
        let mut out = Vec::new();
        append(&mut out, "[::]:5000".parse().unwrap(), 1, &interfaces);
        assert_eq!(
            out[0],
            "[2001:db8:85a3::8a2e]:5000".parse::<SocketAddr>().unwrap()
        );
        assert_eq!(out[1], "192.168.1.20:5000".parse::<SocketAddr>().unwrap());
        let vpn_idx = out
            .iter()
            .position(|a| *a == "10.200.0.2:5000".parse::<SocketAddr>().unwrap())
            .unwrap();
        let tail_idx = out
            .iter()
            .position(|a| *a == "100.64.10.2:5000".parse::<SocketAddr>().unwrap())
            .unwrap();
        let docker_idx = out
            .iter()
            .position(|a| *a == "172.17.0.1:5000".parse::<SocketAddr>().unwrap())
            .unwrap();
        assert!(1 < vpn_idx && 1 < tail_idx);
        assert!(vpn_idx < docker_idx);
        assert!(!out.contains(&"198.18.0.5:5000".parse::<SocketAddr>().unwrap()));
        assert!(!out.contains(&"[fdfe:dcba:9876::1]:5000".parse::<SocketAddr>().unwrap()));
    }

    #[test]
    fn caps_privacy_ipv6_per_prefix_and_deprioritizes_teredo() {
        let mut interfaces = vec![
            iface("en0", "192.168.68.28"),
            iface("teredo", "2001:0:14c9:d502:2401:1ac:b7ed:ad69"),
        ];
        for last in 1..=6 {
            interfaces.push(iface("en0", &format!("240e:36a:8320:1f00::{last}")));
        }
        let mut out = vec!["116.207.111.111:22745".parse().unwrap()];
        append(&mut out, "[::]:57863".parse().unwrap(), 1, &interfaces);

        let prefix_count = out
            .iter()
            .filter(|a| matches!(a.ip(), IpAddr::V6(v6) if v6.segments()[..4] == [0x240e, 0x36a, 0x8320, 0x1f00]))
            .count();
        assert_eq!(prefix_count, 2);
        let lan_idx = out
            .iter()
            .position(|a| *a == "192.168.68.28:57863".parse::<SocketAddr>().unwrap())
            .expect("IPv4 LAN address should not be crowded out");
        let teredo_idx = out
            .iter()
            .position(|a| {
                *a == "[2001:0:14c9:d502:2401:1ac:b7ed:ad69]:57863"
                    .parse::<SocketAddr>()
                    .unwrap()
            })
            .expect("teredo should still appear as fallback");
        assert!(lan_idx < teredo_idx);
    }

    #[test]
    fn preserves_preseeded_active_ipv6_and_caps_prefix_total() {
        let active: SocketAddr = "[240e:36a:8320:1f00:f89a::1]:57863".parse().unwrap();
        let mut interfaces = vec![iface("en0", "192.168.68.28")];
        for last in 1..=6 {
            interfaces.push(iface("en0", &format!("240e:36a:8320:1f00:000{last}::1")));
        }
        let mut out = vec!["116.207.111.111:22745".parse().unwrap(), active];
        append(&mut out, "[::]:57863".parse().unwrap(), 1, &interfaces);

        assert_eq!(out[1], active);
        let prefix_addrs: Vec<SocketAddr> = out
            .iter()
            .copied()
            .filter(|a| {
                matches!(
                    a.ip(),
                    IpAddr::V6(v6) if v6.segments()[..4] == [0x240e, 0x36a, 0x8320, 0x1f00]
                )
            })
            .collect();
        assert_eq!(prefix_addrs.len(), 2);
        assert_eq!(prefix_addrs[0], active);
        assert!(out.contains(&"192.168.68.28:57863".parse().unwrap()));
    }
}
