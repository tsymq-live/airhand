use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use tokio::net::UdpSocket;
use tokio::task::JoinSet;
use tokio::time::timeout;

const DNS_TIMEOUT: Duration = Duration::from_millis(1500);
const FALLBACK_DNS_V4: [IpAddr; 4] = [
    IpAddr::V4(Ipv4Addr::new(223, 5, 5, 5)),
    IpAddr::V4(Ipv4Addr::new(119, 29, 29, 29)),
    IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
    IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicalUplink {
    pub iface_name: String,
    pub v4_if_index: Option<u32>,
    pub v4_ip: Option<Ipv4Addr>,
    pub v6_if_index: Option<u32>,
    pub v6_ip: Option<Ipv6Addr>,
    pub dns_servers: Vec<IpAddr>,
}

impl PhysicalUplink {
    pub fn display_label(&self) -> String {
        match (self.v4_if_index, self.v6_if_index) {
            (Some(v4), Some(v6)) if v4 == v6 => format!("{} (if={v4})", self.iface_name),
            (Some(v4), Some(v6)) => format!("{} (v4={v4}, v6={v6})", self.iface_name),
            (Some(v4), None) => format!("{} (v4={v4})", self.iface_name),
            (None, Some(v6)) => format!("{} (v6={v6})", self.iface_name),
            (None, None) => self.iface_name.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TunEnvironment {
    pub tun_detected: bool,
    pub tun_iface: Option<String>,
    pub physical: Option<PhysicalUplink>,
    pub status: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct AdapterInfo {
    pub name: String,
    pub description: String,
    pub v4_if_index: Option<u32>,
    pub v6_if_index: Option<u32>,
    pub is_up: bool,
    pub is_p2p: bool,
    pub is_tun_type: bool,
    pub is_loopback: bool,
    pub has_v4_gateway: bool,
    pub has_v6_gateway: bool,
    pub v4_metric: u32,
    pub v6_metric: u32,
    pub unicast_ips: Vec<IpAddr>,
    pub dns_servers: Vec<IpAddr>,
}

pub fn env_disabled() -> bool {
    std::env::var("AIRHAND_DISABLE_TUN_BYPASS")
        .ok()
        .is_some_and(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("true")
        })
}

pub fn is_fake_ip_v4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 198 && (b == 18 || b == 19)
}

pub fn is_tun_v6(ip: Ipv6Addr) -> bool {
    let seg = ip.segments();
    // RFC 5180 benchmarking prefix, also used for synthetic DNS answers.
    matches!(&seg[..3], [0x2001, 0x0002, 0] | [0xfdfe, 0xdcba, 0x9876])
}

pub fn is_fake_or_tun_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => is_fake_ip_v4(v4),
        IpAddr::V6(v6) => is_tun_v6(v6),
    }
}

fn is_usable_non_link_local(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            !(v4.is_unspecified()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || is_fake_ip_v4(v4))
        }
        IpAddr::V6(v6) => {
            !(v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || v6.is_unicast_link_local()
                || v6.is_unique_local()
                || is_tun_v6(v6))
                && (v6.segments()[0] & 0xe000) == 0x2000
        }
    }
}

fn is_link_local_or_loopback(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.is_unspecified() || v4.is_loopback() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_unspecified() || v6.is_loopback() || v6.is_unicast_link_local(),
    }
}

pub fn is_tun_iface_name(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    if n.is_empty() {
        return false;
    }
    const PREFIXES: &[&str] = &[
        "utun",
        "tun",
        "tap",
        "wintun",
        "wg",
        "tailscale",
        "zt",
        "ppp",
        "ipsec",
    ];
    if PREFIXES.iter().any(|p| n.starts_with(p)) {
        return true;
    }
    const CONTAINS: &[&str] = &[
        "wintun",
        "clash",
        "mihomo",
        "sing-box",
        "singbox",
        "flclash",
        "hiddify",
        "nekobox",
        "nekoray",
        "surge",
        "wireguard",
        "openvpn",
        "zerotier",
        "tailscale",
        "mullvad",
        "nordlynx",
        "proton",
        "warp",
        "tinc",
        "tun2socks",
    ];
    if CONTAINS.iter().any(|t| n.contains(t)) {
        return true;
    }
    n == "meta"
        || n.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|tok| matches!(tok, "meta" | "tun" | "tap" | "vpn"))
}

pub fn is_virtual_non_uplink_name(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    if n.is_empty() {
        return false;
    }
    const PREFIXES: &[&str] = &[
        "docker",
        "veth",
        "br-",
        "virbr",
        "vmnet",
        "vboxnet",
        "vethernet",
        "cni",
        "flannel",
        "calico",
        "cilium",
        "podman",
        "nerdctl",
        "awdl",
        "llw",
        "bridge",
        "anpi",
        "ap",
        "lo",
        "teredo",
        "lxcbr",
        "incusbr",
        "lxdbr",
        "waydroid",
        "dummy",
        "sit",
        "gre",
        "ip6tnl",
        "ip_vti",
        "xfrm",
        "kube-",
        "tunl",
        "ifb",
        "nlmon",
    ];
    if PREFIXES.iter().any(|p| {
        if *p == "ap" {
            n == "ap1" || n == "ap0"
        } else if *p == "lo" {
            n == "lo" || n.starts_with("lo0") || n.contains("loopback")
        } else {
            n.starts_with(p)
        }
    }) {
        return true;
    }
    const CONTAINS: &[&str] = &[
        "vethernet",
        "hyper-v",
        "wsl",
        "vmware",
        "virtualbox",
        "teredo",
        "6to4",
        "isatap",
        "iphttps",
        "ip-https",
        "loopback",
        "km-test",
        "npcap",
    ];
    CONTAINS.iter().any(|t| n.contains(t))
}

fn is_tun_adapter(a: &AdapterInfo) -> bool {
    a.is_tun_type
        || a.is_p2p
        || is_tun_iface_name(&a.name)
        || is_tun_iface_name(&a.description)
        || a.unicast_ips.iter().copied().any(is_fake_or_tun_ip)
}

fn is_active_tun_adapter(a: &AdapterInfo, default_route_ips: &[IpAddr]) -> bool {
    if !a.is_up || a.is_loopback || !is_tun_adapter(a) {
        return false;
    }
    if a.unicast_ips.iter().copied().any(is_fake_or_tun_ip) {
        return true;
    }
    if (is_virtual_non_uplink_name(&a.name) || is_virtual_non_uplink_name(&a.description))
        && !is_proxy_vpn_name(&a.name)
        && !is_proxy_vpn_name(&a.description)
    {
        return false;
    }
    let owns_default_ip = a
        .unicast_ips
        .iter()
        .any(|ip| default_route_ips.contains(&ip.to_canonical()));
    if owns_default_ip {
        return true;
    }
    let has_non_ll = a.unicast_ips.iter().any(|ip| !is_link_local_or_loopback(*ip));
    if !has_non_ll {
        // Guards against idle macOS `utun0`/`utun1` system sockets that only carry `fe80::`.
        return false;
    }
    a.has_v4_gateway
        || a.has_v6_gateway
        || a.is_tun_type
        || is_tun_iface_name(&a.description)
        || is_proxy_vpn_name(&a.name)
}

fn is_proxy_vpn_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    const EXPLICIT: &[&str] = &[
        "wintun",
        "clash",
        "mihomo",
        "sing-box",
        "singbox",
        "flclash",
        "hiddify",
        "nekobox",
        "nekoray",
        "surge",
        "wireguard",
        "openvpn",
        "zerotier",
        "tailscale",
        "mullvad",
        "nordlynx",
        "proton",
        "warp",
        "wg",
        "tun2socks",
    ];
    EXPLICIT.iter().any(|t| n.contains(t)) || n == "meta"
}

fn pick_v4_ip(a: &AdapterInfo) -> Option<Ipv4Addr> {
    a.unicast_ips.iter().find_map(|ip| match ip.to_canonical() {
        IpAddr::V4(v4) if is_usable_non_link_local(IpAddr::V4(v4)) => Some(v4),
        _ => None,
    })
}

fn pick_v6_ip(a: &AdapterInfo) -> Option<Ipv6Addr> {
    a.unicast_ips.iter().find_map(|ip| match ip.to_canonical() {
        IpAddr::V6(v6) if is_usable_non_link_local(IpAddr::V6(v6)) => Some(v6),
        _ => None,
    })
}

fn preferred_iface_bonus(a: &AdapterInfo) -> u8 {
    let combined = format!("{} {}", a.name, a.description).to_ascii_lowercase();
    if combined.starts_with("en0")
        || combined.contains("ethernet")
        || combined.contains("wi-fi")
        || combined.contains("wlan")
        || combined.starts_with("eth")
        || combined.starts_with("enp")
        || combined.starts_with("eno")
        || combined.starts_with("ens")
        || combined.starts_with("enx")
        || combined.starts_with("wlp")
        || combined.starts_with("wlx")
        || combined.starts_with("wwan")
        || combined.starts_with("bond")
    {
        0
    } else if combined.starts_with("en") {
        1
    } else {
        2
    }
}

fn build_uplink(a: &AdapterInfo) -> PhysicalUplink {
    let v4_ip = pick_v4_ip(a);
    let v6_ip = pick_v6_ip(a);
    let mut dns = Vec::new();
    for &raw in &a.dns_servers {
        let ip = raw.to_canonical();
        if !is_link_local_or_loopback(ip) && !is_fake_or_tun_ip(ip) && !dns.contains(&ip) {
            dns.push(ip);
        }
    }
    for fb in FALLBACK_DNS_V4 {
        if !dns.contains(&fb) {
            dns.push(fb);
        }
    }
    PhysicalUplink {
        iface_name: a.name.clone(),
        v4_if_index: a.v4_if_index.filter(|&i| i != 0).filter(|_| v4_ip.is_some()),
        v4_ip,
        v6_if_index: a.v6_if_index.filter(|&i| i != 0).filter(|_| v6_ip.is_some()),
        v6_ip,
        dns_servers: dns,
    }
}

fn ranked_adapters(adapters: &[AdapterInfo]) -> Vec<&AdapterInfo> {
    let mut physical_cands: Vec<&AdapterInfo> = adapters
        .iter()
        .filter(|a| {
            a.is_up
                && !a.is_loopback
                && !is_tun_adapter(a)
                && !is_virtual_non_uplink_name(&a.name)
                && !is_virtual_non_uplink_name(&a.description)
        })
        .filter(|a| {
            let has_v4 = pick_v4_ip(a).is_some() && a.v4_if_index.is_some_and(|i| i != 0);
            let has_v6 = pick_v6_ip(a).is_some() && a.v6_if_index.is_some_and(|i| i != 0);
            has_v4 || has_v6
        })
        .collect();

    physical_cands.sort_by_key(|a| {
        let has_v4_gw = a.has_v4_gateway;
        let has_v6_gw = a.has_v6_gateway;
        let has_v4 = pick_v4_ip(a).is_some();
        (
            !has_v4_gw,
            a.v4_metric,
            !has_v4,
            preferred_iface_bonus(a),
            !has_v6_gw,
            a.v6_metric,
        )
    });

    physical_cands
}

// Give each interface a chance before taking temporary addresses on the same NIC.
#[cfg(any(windows, test))]
pub(crate) fn probe_sources(
    primary: &PhysicalUplink,
    adapters: &[AdapterInfo],
) -> Vec<PhysicalUplink> {
    let mut sources = vec![primary.clone()];
    let ranked = ranked_adapters(adapters);
    for a in &ranked {
        if a.name != primary.iface_name {
            sources.push(build_uplink(a));
        }
    }
    for a in ranked {
        for &ip in &a.unicast_ips {
            if !is_usable_non_link_local(ip) {
                continue;
            }
            let mut up = build_uplink(a);
            match ip.to_canonical() {
                IpAddr::V6(ip) => {
                    up.v6_ip = Some(ip);
                    up.v4_ip = None;
                    up.v4_if_index = None;
                }
                IpAddr::V4(ip) => {
                    up.v4_ip = Some(ip);
                    up.v6_ip = None;
                    up.v6_if_index = None;
                }
            }
            if !sources.iter().any(|s| {
                s.iface_name == up.iface_name
                    && (up.v6_ip.is_some() && up.v6_ip == s.v6_ip
                        || up.v4_ip.is_some() && up.v4_ip == s.v4_ip)
            }) {
                sources.push(up);
            }
        }
    }
    sources
}

pub(crate) fn select_tun_env(
    adapters: &[AdapterInfo],
    default_route_ips: &[IpAddr],
) -> TunEnvironment {
    let active_tun = adapters
        .iter()
        .find(|a| is_active_tun_adapter(a, default_route_ips));
    let route_hits_tun = default_route_ips
        .iter()
        .copied()
        .any(is_fake_or_tun_ip);
    let tun_detected = active_tun.is_some() || route_hits_tun;
    let tun_iface = active_tun
        .map(|a| a.name.clone())
        .or_else(|| route_hits_tun.then(|| "default-route-tun".to_string()));

    let physical_cands = ranked_adapters(adapters);
    let physical = physical_cands.first().map(|a| build_uplink(a));
    let status = if !tun_detected {
        "none".to_string()
    } else if physical.is_some() {
        "ready".to_string()
    } else {
        "no_physical_uplink".to_string()
    };

    TunEnvironment {
        tun_detected,
        tun_iface,
        physical,
        status,
    }
}

fn probe_default_route_ips() -> Vec<IpAddr> {
    let mut out = Vec::new();
    for target in ["1.1.1.1:53", "[2606:4700:4700::1111]:53"] {
        let Ok(to) = target.parse::<SocketAddr>() else {
            continue;
        };
        let bind_addr: SocketAddr = if to.is_ipv4() {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        };
        if let Ok(sock) = std::net::UdpSocket::bind(bind_addr)
            && sock.connect(to).is_ok()
            && let Ok(local) = sock.local_addr()
        {
            let ip = local.ip().to_canonical();
            if !ip.is_unspecified() && !out.contains(&ip) {
                out.push(ip);
            }
        }
    }
    out
}

pub async fn detect_tun_env() -> TunEnvironment {
    if env_disabled() {
        return TunEnvironment {
            tun_detected: false,
            tun_iface: None,
            physical: None,
            status: "disabled".to_string(),
        };
    }
    tokio::task::spawn_blocking(detect_tun_env_blocking)
        .await
        .unwrap_or_else(|_| TunEnvironment {
            tun_detected: false,
            tun_iface: None,
            physical: None,
            status: "unsupported_os".to_string(),
        })
}

pub(crate) async fn detect_physical_uplink_fallback() -> (Option<PhysicalUplink>, String) {
    if env_disabled() {
        return (None, "disabled".to_string());
    }
    tokio::task::spawn_blocking(|| {
        let mut env = detect_tun_env_blocking();
        if env.physical.is_some() {
            env.tun_detected = true;
            apply_os_bypass_gate(&mut env);
            return (env.physical, env.status);
        }
        // Even if TUN wasn't detected by local adapter state (e.g. external Fake-IP router),
        // select_tun_env already picks the best physical uplink whenever one exists.
        let adapters = collect_adapters();
        let routes = probe_default_route_ips();
        env = select_tun_env(&adapters, &routes);
        env.tun_detected = true;
        apply_os_bypass_gate(&mut env);
        (env.physical, env.status)
    })
    .await
    .unwrap_or_else(|_| (None, "none".to_string()))
}

fn detect_tun_env_blocking() -> TunEnvironment {
    let routes = probe_default_route_ips();
    let adapters = collect_adapters();
    let mut env = select_tun_env(&adapters, &routes);
    apply_os_bypass_gate(&mut env);
    env
}

#[allow(unused_variables)]
fn apply_os_bypass_gate(env: &mut TunEnvironment) {
    #[cfg(target_os = "linux")]
    if env.tun_detected
        && let Some(ref uplink) = env.physical
        && !probe_linux_bind_device(&uplink.iface_name)
    {
        env.physical = None;
        env.status = "unsupported_unprivileged".to_string();
    }

    #[cfg(not(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "linux"
    )))]
    if env.tun_detected {
        env.physical = None;
        env.status = "unsupported_os".to_string();
    }
}

#[cfg(target_os = "linux")]
fn probe_linux_bind_device(iface_name: &str) -> bool {
    use socket2::{Domain, Protocol, Socket, Type};
    let Ok(s) = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)) else {
        return false;
    };
    s.bind_device(Some(iface_name.as_bytes())).is_ok()
}

#[cfg(windows)]
pub(crate) fn collect_adapters() -> Vec<AdapterInfo> {
    use std::ffi::CStr;
    use std::ptr;
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses,
        IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6,
    };

    const GAA_FLAG_INCLUDE_GATEWAYS: u32 = 0x0080;
    const IF_OPER_STATUS_UP: i32 = 1;
    const IF_TYPE_PPP: u32 = 23;
    const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
    const IF_TYPE_PROP_VIRTUAL: u32 = 53;
    const IF_TYPE_TUNNEL: u32 = 131;

    unsafe fn parse_sockaddr(sa: *const SOCKADDR) -> Option<IpAddr> {
        if sa.is_null() {
            return None;
        }
        let family = unsafe { (*sa).sa_family };
        if family == AF_INET {
            let sin = unsafe { &*(sa as *const SOCKADDR_IN) };
            let raw = unsafe { sin.sin_addr.S_un.S_addr };
            Some(IpAddr::V4(Ipv4Addr::from(raw.to_ne_bytes())))
        } else if family == AF_INET6 {
            let sin6 = unsafe { &*(sa as *const SOCKADDR_IN6) };
            let bytes = unsafe { sin6.sin6_addr.u.Byte };
            Some(IpAddr::V6(Ipv6Addr::from(bytes)))
        } else {
            None
        }
    }

    unsafe fn wide_to_string(ptr_w: *const u16) -> String {
        if ptr_w.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while len < 512 && unsafe { *ptr_w.add(len) } != 0 {
            len += 1;
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr_w, len) };
        String::from_utf16_lossy(slice)
    }

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_INCLUDE_GATEWAYS;
    let mut size: u32 = 32 * 1024;
    let mut buf: Vec<u64> = Vec::new();
    let mut ok = false;
    for _ in 0..4 {
        buf.resize((size as usize).div_ceil(8), 0);
        let ret = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC as u32,
                flags,
                ptr::null(),
                buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut size,
            )
        };
        if ret == ERROR_SUCCESS {
            ok = true;
            break;
        }
        if ret != ERROR_BUFFER_OVERFLOW {
            return Vec::new();
        }
    }
    if !ok || buf.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !cur.is_null() {
        let a = unsafe { &*cur };
        let friendly = unsafe { wide_to_string(a.FriendlyName) };
        let desc = unsafe { wide_to_string(a.Description) };
        let name = if !friendly.is_empty() {
            friendly
        } else if !a.AdapterName.is_null() {
            unsafe { CStr::from_ptr(a.AdapterName as _) }
                .to_string_lossy()
                .into_owned()
        } else {
            String::new()
        };

        let v4_idx = unsafe { a.Anonymous1.Anonymous.IfIndex };
        let v6_idx = a.Ipv6IfIndex;
        let if_type = a.IfType;

        let mut unicast_ips = Vec::new();
        let mut u = a.FirstUnicastAddress;
        while !u.is_null() {
            let item = unsafe { &*u };
            if item.DadState == windows_sys::Win32::Networking::WinSock::IpDadStatePreferred
                && item.PreferredLifetime > 0
                && let Some(ip) = unsafe { parse_sockaddr(item.Address.lpSockaddr) }
            {
                unicast_ips.push((ip, item.PreferredLifetime));
            }
            u = item.Next;
        }

        // Prefer long-lived addresses over rotating temporary IPv6 sources.
        unicast_ips.sort_by_key(|(_, life)| std::cmp::Reverse(*life));
        let unicast_ips = unicast_ips.into_iter().map(|(ip, _)| ip).collect();
        let mut has_v4_gateway = false;
        let mut has_v6_gateway = false;
        let mut gw = a.FirstGatewayAddress;
        while !gw.is_null() {
            let item = unsafe { &*gw };
            if let Some(ip) = unsafe { parse_sockaddr(item.Address.lpSockaddr) } {
                match ip.to_canonical() {
                    IpAddr::V4(_) => has_v4_gateway = true,
                    IpAddr::V6(_) => has_v6_gateway = true,
                }
            }
            gw = item.Next;
        }

        let mut dns_servers = Vec::new();
        let mut d = a.FirstDnsServerAddress;
        while !d.is_null() {
            let item = unsafe { &*d };
            if let Some(ip) = unsafe { parse_sockaddr(item.Address.lpSockaddr) } {
                dns_servers.push(ip);
            }
            d = item.Next;
        }

        out.push(AdapterInfo {
            name,
            description: desc,
            v4_if_index: (v4_idx != 0).then_some(v4_idx),
            v6_if_index: (v6_idx != 0).then_some(v6_idx),
            is_up: a.OperStatus == IF_OPER_STATUS_UP,
            is_p2p: if_type == IF_TYPE_PPP || if_type == IF_TYPE_TUNNEL,
            is_tun_type: if_type == IF_TYPE_TUNNEL
                || if_type == IF_TYPE_PROP_VIRTUAL
                || if_type == IF_TYPE_PPP,
            is_loopback: if_type == IF_TYPE_SOFTWARE_LOOPBACK,
            has_v4_gateway,
            has_v6_gateway,
            v4_metric: a.Ipv4Metric,
            v6_metric: a.Ipv6Metric,
            unicast_ips,
            dns_servers,
        });

        cur = a.Next;
    }
    out
}

#[cfg(not(windows))]
fn collect_adapters() -> Vec<AdapterInfo> {
    use std::collections::BTreeMap;
    use if_addrs::IfOperStatus;

    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let resolv_dns = read_resolv_conf_dns();
    #[cfg(target_os = "linux")]
    let linux_gws = read_linux_default_gateways();
    #[cfg(target_os = "linux")]
    let linux_v6_gws = read_linux_ipv6_default_gateways();

    let mut by_name: BTreeMap<String, AdapterInfo> = BTreeMap::new();
    for iface in ifaces {
        let ip = iface.ip().to_canonical();
        let is_up = iface.oper_status == IfOperStatus::Up;
        let idx = iface.index.or_else(|| iface_index_by_name(&iface.name));
        let entry = by_name.entry(iface.name.clone()).or_insert_with(|| AdapterInfo {
            name: iface.name.clone(),
            description: String::new(),
            v4_if_index: idx,
            v6_if_index: idx,
            is_up,
            is_p2p: iface.is_p2p,
            is_tun_type: is_tun_iface_name(&iface.name),
            is_loopback: iface.is_loopback(),
            has_v4_gateway: false,
            has_v6_gateway: false,
            v4_metric: 100,
            v6_metric: 100,
            unicast_ips: Vec::new(),
            dns_servers: resolv_dns.clone(),
        });
        entry.is_up |= is_up;
        entry.is_p2p |= iface.is_p2p;
        entry.is_loopback |= iface.is_loopback();
        if entry.v4_if_index.is_none() {
            entry.v4_if_index = idx;
        }
        if entry.v6_if_index.is_none() {
            entry.v6_if_index = idx;
        }
        if !entry.unicast_ips.contains(&ip) {
            entry.unicast_ips.push(ip);
        }
    }

    #[cfg(target_os = "linux")]
    for (name, metric) in linux_gws {
        if let Some(a) = by_name.get_mut(&name) {
            a.has_v4_gateway = true;
            a.v4_metric = a.v4_metric.min(metric);
        }
    }
    #[cfg(target_os = "linux")]
    for (name, metric) in linux_v6_gws {
        if let Some(a) = by_name.get_mut(&name) {
            a.has_v6_gateway = true;
            a.v6_metric = a.v6_metric.min(metric);
        }
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    for a in by_name.values_mut() {
        // On macOS/iOS, any up non-loopback non-TUN physical interface with a usable non-link-local IP
        // can reach its gateway; prefer en0 over other en* interfaces.
        if !is_tun_adapter(a) && !is_virtual_non_uplink_name(&a.name) {
            if pick_v4_ip(a).is_some() {
                a.has_v4_gateway = true;
                a.v4_metric = if a.name == "en0" { 10 } else { 50 };
            }
            if pick_v6_ip(a).is_some() {
                a.has_v6_gateway = true;
                a.v6_metric = if a.name == "en0" { 10 } else { 50 };
            }
        } else if is_tun_adapter(a) && a.unicast_ips.iter().any(|ip| !is_link_local_or_loopback(*ip)) {
            a.has_v4_gateway = a.unicast_ips.iter().any(|ip| ip.is_ipv4());
            a.has_v6_gateway = a.unicast_ips.iter().any(|ip| ip.is_ipv6() && !is_link_local_or_loopback(*ip));
        }
    }

    by_name.into_values().collect()
}

#[cfg(not(windows))]
fn iface_index_by_name(name: &str) -> Option<u32> {
    let Ok(cstr) = std::ffi::CString::new(name) else {
        return None;
    };
    let idx = unsafe { libc::if_nametoindex(cstr.as_ptr()) };
    (idx != 0).then_some(idx)
}

#[cfg(not(windows))]
fn read_resolv_conf_dns() -> Vec<IpAddr> {
    let mut out = Vec::new();
    #[cfg(target_os = "linux")]
    let paths: &[&str] = &[
        "/run/systemd/resolve/resolv.conf",
        "/run/NetworkManager/no-stub-resolv.conf",
        "/etc/resolv.conf",
    ];
    #[cfg(not(target_os = "linux"))]
    let paths: &[&str] = &["/etc/resolv.conf"];

    for path in paths {
        if let Ok(text) = std::fs::read_to_string(path) {
            parse_resolv_conf(&text, &mut out);
        }
    }
    out
}

#[cfg(not(windows))]
fn parse_resolv_conf(text: &str, out: &mut Vec<IpAddr>) {
    for line in text.lines() {
        let line = line.split(['#', ';']).next().unwrap_or("").trim();
        let mut parts = line.split_whitespace();
        if parts.next() == Some("nameserver")
            && let Some(tok) = parts.next()
            && let Ok(ip) = tok.parse::<IpAddr>()
        {
            let ip = ip.to_canonical();
            if !is_link_local_or_loopback(ip) && !is_fake_or_tun_ip(ip) && !out.contains(&ip) {
                out.push(ip);
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn read_linux_default_gateways() -> Vec<(String, u32)> {
    let Ok(text) = std::fs::read_to_string("/proc/net/route") else {
        return Vec::new();
    };
    parse_linux_proc_route(&text)
}

#[cfg(target_os = "linux")]
fn parse_linux_proc_route(text: &str) -> Vec<(String, u32)> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 8 {
            continue;
        }
        let iface = cols[0];
        let dest = cols[1];
        let flags = u32::from_str_radix(cols[3], 16).unwrap_or(0);
        let metric = cols[6].parse::<u32>().unwrap_or(100);
        let mask = cols[7];
        let is_default_dest = dest == "00000000";
        let is_default_mask = mask == "00000000" || mask == "00000080";
        if is_default_dest && is_default_mask && (flags & 0x1) != 0 && iface != "lo" {
            out.push((iface.to_string(), metric));
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn read_linux_ipv6_default_gateways() -> Vec<(String, u32)> {
    let Ok(text) = std::fs::read_to_string("/proc/net/ipv6_route") else {
        return Vec::new();
    };
    parse_linux_proc_ipv6_route(&text)
}

#[cfg(target_os = "linux")]
fn parse_linux_proc_ipv6_route(text: &str) -> Vec<(String, u32)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 {
            continue;
        }
        let dest = cols[0];
        let Ok(plen) = u32::from_str_radix(cols[1], 16) else {
            continue;
        };
        let metric = u32::from_str_radix(cols[5], 16).unwrap_or(1024);
        let flags = u32::from_str_radix(cols[8], 16).unwrap_or(0);
        let iface = cols[9];
        let is_default = (dest.eq_ignore_ascii_case("00000000000000000000000000000000")
            && (plen == 0 || plen == 1))
            || (dest.eq_ignore_ascii_case("80000000000000000000000000000000") && plen == 1);
        // RTF_UP = 0x0001, RTF_REJECT = 0x0200
        if is_default && (flags & 0x0001) != 0 && (flags & 0x0200) == 0 && iface != "lo" {
            out.push((iface.to_string(), metric));
        }
    }
    out
}

pub(crate) fn split_host_port(addr: &str) -> Result<(&str, u16)> {
    let trimmed = addr.trim();
    let (host, port_str) = trimmed
        .rsplit_once(':')
        .ok_or_else(|| anyhow!("missing port in {addr:?}"))?;
    let port: u16 = port_str
        .parse()
        .with_context(|| format!("invalid port in {addr:?}"))?;
    let host = host.trim_matches(['[', ']']);
    if host.is_empty() {
        bail!("empty host in {addr:?}");
    }
    Ok((host, port))
}

pub(crate) fn encode_dns_query(host: &str, qtype: u16, txid: u16) -> Option<Vec<u8>> {
    let host = host.trim().trim_end_matches('.');
    if host.is_empty() || host.len() > 253 {
        return None;
    }
    let mut pkt = Vec::with_capacity(32 + host.len());
    pkt.extend_from_slice(&txid.to_be_bytes());
    pkt.extend_from_slice(&0x0100u16.to_be_bytes()); // standard query, RD=1
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT=0
    pkt.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT=0
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT=0
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        pkt.push(label.len() as u8);
        pkt.extend_from_slice(label.as_bytes());
    }
    pkt.push(0);
    pkt.extend_from_slice(&qtype.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QCLASS=IN
    Some(pkt)
}

fn skip_dns_name(pkt: &[u8], mut offset: usize) -> Option<usize> {
    let mut hops = 0usize;
    loop {
        if offset >= pkt.len() || hops > 16 {
            return None;
        }
        let b = pkt[offset];
        if b == 0 {
            return Some(offset + 1);
        }
        if (b & 0xC0) == 0xC0 {
            if offset + 1 >= pkt.len() {
                return None;
            }
            return Some(offset + 2);
        }
        if (b & 0xC0) != 0 {
            return None;
        }
        let len = b as usize;
        offset = offset.checked_add(1 + len)?;
        if offset > pkt.len() {
            return None;
        }
        hops += 1;
    }
}

pub(crate) fn parse_dns_response(pkt: &[u8], expected_txid: u16) -> Vec<IpAddr> {
    if pkt.len() < 12 {
        return Vec::new();
    }
    let txid = u16::from_be_bytes([pkt[0], pkt[1]]);
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    if txid != expected_txid || (flags & 0x8000) == 0 || (flags & 0x000F) != 0 {
        return Vec::new();
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
    let ancount = u16::from_be_bytes([pkt[6], pkt[7]]) as usize;

    let mut off = 12usize;
    for _ in 0..qdcount {
        let Some(next) = skip_dns_name(pkt, off) else {
            return Vec::new();
        };
        off = match next.checked_add(4) {
            Some(v) if v <= pkt.len() => v,
            _ => return Vec::new(),
        };
    }

    let mut out = Vec::new();
    for _ in 0..ancount {
        let Some(next) = skip_dns_name(pkt, off) else {
            break;
        };
        if next + 10 > pkt.len() {
            break;
        }
        let rtype = u16::from_be_bytes([pkt[next], pkt[next + 1]]);
        let rclass = u16::from_be_bytes([pkt[next + 2], pkt[next + 3]]);
        let rdlen = u16::from_be_bytes([pkt[next + 8], pkt[next + 9]]) as usize;
        let rdata_start = next + 10;
        let Some(rdata_end) = rdata_start.checked_add(rdlen) else {
            break;
        };
        if rdata_end > pkt.len() {
            break;
        }
        if rclass == 1 {
            match (rtype, rdlen) {
                (1, 4) => {
                    let ip = IpAddr::V4(Ipv4Addr::new(
                        pkt[rdata_start],
                        pkt[rdata_start + 1],
                        pkt[rdata_start + 2],
                        pkt[rdata_start + 3],
                    ));
                    if !is_link_local_or_loopback(ip) && !is_fake_or_tun_ip(ip) {
                        out.push(ip);
                    }
                }
                (28, 16) => {
                    let mut arr = [0u8; 16];
                    arr.copy_from_slice(&pkt[rdata_start..rdata_end]);
                    let ip = IpAddr::V6(Ipv6Addr::from(arr));
                    if !is_link_local_or_loopback(ip) && !is_fake_or_tun_ip(ip) {
                        out.push(ip);
                    }
                }
                _ => {}
            }
        }
        off = rdata_end;
    }
    out
}

async fn query_dns_once(
    dns_server: SocketAddr,
    host: &str,
    qtype: u16,
    uplink: &PhysicalUplink,
) -> Vec<IpAddr> {
    let txid: u16 = rand::random();
    let Some(query) = encode_dns_query(host, qtype, txid) else {
        return Vec::new();
    };
    let Ok(std_sock) = crate::udp::bind_on_uplink_single(dns_server, uplink) else {
        return Vec::new();
    };
    if std_sock.set_nonblocking(true).is_err() {
        return Vec::new();
    }
    let Ok(sock) = UdpSocket::from_std(std_sock) else {
        return Vec::new();
    };
    if sock.send_to(&query, dns_server).await.is_err() {
        return Vec::new();
    }
    let mut buf = [0u8; 1500];
    let deadline = tokio::time::Instant::now() + DNS_TIMEOUT;
    loop {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() {
            return Vec::new();
        }
        match timeout(rem, sock.recv_from(&mut buf)).await {
            Ok(Ok((n, _from))) => {
                let ips = parse_dns_response(&buf[..n], txid);
                if !ips.is_empty() {
                    return ips;
                }
                // Check if valid empty response matching txid -> stop waiting
                if n >= 12
                    && u16::from_be_bytes([buf[0], buf[1]]) == txid
                    && (u16::from_be_bytes([buf[2], buf[3]]) & 0x8000) != 0
                {
                    return Vec::new();
                }
            }
            _ => return Vec::new(),
        }
    }
}

pub async fn resolve_via_uplink(
    addr: &str,
    uplink: &PhysicalUplink,
) -> Result<Vec<SocketAddr>> {
    let (host, port) = split_host_port(addr)?;
    if let Ok(ip) = host.parse::<IpAddr>() {
        let ip = ip.to_canonical();
        if is_fake_or_tun_ip(ip) {
            bail!("address {addr} uses a Fake-IP / TUN address");
        }
        return Ok(vec![SocketAddr::new(ip, port)]);
    }

    let servers: Vec<SocketAddr> = uplink
        .dns_servers
        .iter()
        .copied()
        .filter(|ip| {
            (ip.is_ipv4() && uplink.v4_if_index.is_some())
                || (ip.is_ipv6() && uplink.v6_if_index.is_some())
        })
        .take(3)
        .map(|ip| SocketAddr::new(ip, 53))
        .collect();
    if servers.is_empty() {
        bail!("physical uplink {} has no compatible DNS path", uplink.iface_name);
    }

    let mut qtypes = Vec::new();
    if uplink.v6_if_index.is_some() {
        qtypes.push(28u16);
    }
    if uplink.v4_if_index.is_some() {
        qtypes.push(1u16);
    }
    if qtypes.is_empty() {
        bail!("physical uplink {} has no active address family", uplink.iface_name);
    }

    let mut set = JoinSet::new();
    for server in servers {
        for &qtype in &qtypes {
            let h = host.to_string();
            let u = uplink.clone();
            set.spawn(async move { query_dns_once(server, &h, qtype, &u).await });
        }
    }

    let mut ips = Vec::new();
    while let Some(res) = set.join_next().await {
        if let Ok(found) = res {
            for ip in found {
                let ip = ip.to_canonical();
                if !ips.contains(&ip) {
                    ips.push(ip);
                }
            }
        }
    }
    if ips.is_empty() {
        bail!("bypass DNS failed to resolve {addr}");
    }

    let mut out = Vec::with_capacity(ips.len());
    for ip in ips {
        out.push(SocketAddr::new(ip, port));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter(name: &str, ips: &[&str]) -> AdapterInfo {
        AdapterInfo {
            name: name.to_string(),
            description: name.to_string(),
            v4_if_index: Some(5),
            v6_if_index: Some(5),
            is_up: true,
            is_p2p: false,
            is_tun_type: false,
            is_loopback: false,
            has_v4_gateway: false,
            has_v6_gateway: false,
            v4_metric: 25,
            v6_metric: 25,
            unicast_ips: ips.iter().map(|s| s.parse().unwrap()).collect(),
            dns_servers: vec![],
        }
    }

    #[test]
    fn physical_sources_include_other_nics_before_aliases_and_skip_tun() {
        let eth = adapter("Ethernet", &["192.168.1.2", "240e::1", "240e::2", "fe80::1"]);
        let wifi = adapter("Wi-Fi", &["192.168.2.2", "240e::3"]);
        let tun = adapter("Clash", &["198.18.0.1", "240e::4"]);
        let sources = probe_sources(&build_uplink(&eth), &[eth, wifi, tun]);
        assert_eq!(sources.len(), 3);
        assert_eq!(sources[1].iface_name, "Wi-Fi");
        assert_eq!(sources[2].v6_ip, Some("240e::2".parse().unwrap()));
        assert_eq!(sources[2].v4_ip, None);
    }

    #[test]
    fn classifiers_recognize_fake_ip_tun_and_virtual_names() {
        assert!(is_fake_ip_v4("198.18.0.1".parse().unwrap()));
        assert!(is_fake_ip_v4("198.19.255.254".parse().unwrap()));
        assert!(!is_fake_ip_v4("198.20.0.1".parse().unwrap()));
        assert!(is_fake_or_tun_ip("[fdfe:dcba:9876::1]:443".parse::<SocketAddr>().unwrap().ip()));
        assert!(!is_fake_or_tun_ip("240e:369::1".parse().unwrap()));

        assert!(is_tun_iface_name("utun4"));
        assert!(is_tun_iface_name("Mihomo"));
        assert!(is_tun_v6("2001:2::6".parse().unwrap()));
        assert!(is_tun_v6("2001:2:0:ffff::1".parse().unwrap()));
        assert!(!is_tun_v6("2001:2:1::6".parse().unwrap()));
        assert!(!is_tun_v6("2001:db8::6".parse().unwrap()));
        assert!(is_tun_iface_name("Clash"));
        assert!(is_tun_iface_name("Meta"));
        assert!(is_tun_iface_name("Wintun Userspace Tunnel"));
        assert!(!is_tun_iface_name("Ethernet"));
        assert!(!is_tun_iface_name("Realtek Gaming 2.5GbE"));
        // Do not over-match "meta" as substring in unrelated words
        assert!(!is_tun_iface_name("metal-lan"));

        assert!(is_virtual_non_uplink_name("vEthernet (WSL (Hyper-V firewall))"));
        assert!(is_virtual_non_uplink_name("docker0"));
        assert!(is_virtual_non_uplink_name("awdl0"));
        assert!(!is_virtual_non_uplink_name("en0"));
    }

    #[test]
    fn detects_windows_clash_tun_and_selects_physical_uplink() {
        let mut clash = adapter("Clash", &["198.18.0.1", "fdfe:dcba:9876::1"]);
        clash.v4_if_index = Some(42);
        clash.v6_if_index = Some(42);
        clash.is_tun_type = true;
        clash.has_v4_gateway = true;
        clash.v4_metric = 0;

        let mut wifi = adapter("WLAN", &["192.168.2.196", "240e:369:811f::10", "fe80::1"]);
        wifi.v4_if_index = Some(12);
        wifi.v6_if_index = Some(12);
        wifi.has_v4_gateway = true;
        wifi.has_v6_gateway = true;
        wifi.v4_metric = 35;
        wifi.dns_servers = vec!["192.168.2.1".parse().unwrap(), "198.18.0.2".parse().unwrap()];

        let mut wsl = adapter("vEthernet (WSL)", &["172.26.144.1"]);
        wsl.v4_if_index = Some(20);
        wsl.has_v4_gateway = true;
        wsl.v4_metric = 15;

        let env = select_tun_env(
            &[wsl, clash, wifi],
            &["198.18.0.1".parse().unwrap(), "fdfe:dcba:9876::1".parse().unwrap()],
        );
        assert!(env.tun_detected);
        assert_eq!(env.tun_iface.as_deref(), Some("Clash"));
        assert_eq!(env.status, "ready");
        let phys = env.physical.unwrap();
        assert_eq!(phys.iface_name, "WLAN");
        assert_eq!(phys.v4_if_index, Some(12));
        assert_eq!(phys.v4_ip, Some("192.168.2.196".parse().unwrap()));
        assert_eq!(phys.v6_ip, Some("240e:369:811f::10".parse().unwrap()));
        assert!(phys.dns_servers.contains(&"192.168.2.1".parse().unwrap()));
        assert!(!phys.dns_servers.contains(&"198.18.0.2".parse().unwrap()));
    }

    #[test]
    fn macos_idle_utun_link_local_only_is_not_flagged_as_tun() {
        let mut utun0 = adapter("utun0", &["fe80::1"]);
        utun0.is_p2p = true;
        utun0.v4_if_index = Some(7);
        utun0.v6_if_index = Some(7);

        let mut en0 = adapter("en0", &["192.168.1.55"]);
        en0.v4_if_index = Some(6);
        en0.has_v4_gateway = true;
        en0.v4_metric = 10;

        let env = select_tun_env(&[utun0, en0], &["192.168.1.55".parse().unwrap()]);
        assert!(!env.tun_detected);
        assert_eq!(env.status, "none");
        assert_eq!(env.physical.as_ref().map(|p| p.iface_name.as_str()), Some("en0"));
    }

    #[test]
    fn macos_active_utun_with_tun_address_is_detected() {
        let mut utun0 = adapter("utun0", &["fe80::1"]);
        utun0.is_p2p = true;
        let mut utun4 = adapter("utun4", &["198.18.0.1", "fdfe:dcba:9876::1"]);
        utun4.is_p2p = true;
        utun4.has_v4_gateway = true;

        let mut en0 = adapter("en0", &["192.168.1.55"]);
        en0.v4_if_index = Some(6);
        en0.has_v4_gateway = true;

        let env = select_tun_env(&[utun0, utun4, en0], &["198.18.0.1".parse().unwrap()]);
        assert!(env.tun_detected);
        assert_eq!(env.tun_iface.as_deref(), Some("utun4"));
        assert_eq!(env.status, "ready");
        assert_eq!(env.physical.unwrap().iface_name, "en0");
    }

    #[test]
    fn dns_encode_and_parse_handles_cname_compression_and_filters_fake_ip() {
        let txid = 0x1234;
        let query = encode_dns_query("relay.example.com", 1, txid).unwrap();
        // Build response: header + question + 3 answers:
        // 1) CNAME compressed pointer 0xC00C -> target (skipped)
        // 2) A 198.18.0.55 (filtered out as Fake-IP!)
        // 3) A 128.14.226.227 (kept!)
        // 4) AAAA 2001:db8::1 (kept!)
        let mut resp = Vec::new();
        resp.extend_from_slice(&txid.to_be_bytes());
        resp.extend_from_slice(&0x8180u16.to_be_bytes()); // standard response, noerror
        resp.extend_from_slice(&1u16.to_be_bytes()); // qd=1
        resp.extend_from_slice(&4u16.to_be_bytes()); // an=4
        resp.extend_from_slice(&0u16.to_be_bytes());
        resp.extend_from_slice(&0u16.to_be_bytes());
        resp.extend_from_slice(&query[12..]); // copy question

        // Answer 1: CNAME
        resp.extend_from_slice(&[0xC0, 0x0C]);
        resp.extend_from_slice(&5u16.to_be_bytes()); // CNAME
        resp.extend_from_slice(&1u16.to_be_bytes()); // IN
        resp.extend_from_slice(&60u32.to_be_bytes());
        resp.extend_from_slice(&4u16.to_be_bytes());
        resp.extend_from_slice(&[2, b'c', b'n', 0]);

        // Answer 2: Fake-IP A
        resp.extend_from_slice(&[0xC0, 0x0C]);
        resp.extend_from_slice(&1u16.to_be_bytes());
        resp.extend_from_slice(&1u16.to_be_bytes());
        resp.extend_from_slice(&60u32.to_be_bytes());
        resp.extend_from_slice(&4u16.to_be_bytes());
        resp.extend_from_slice(&[198, 18, 0, 55]);

        // Answer 3: Real A
        resp.extend_from_slice(&[0xC0, 0x0C]);
        resp.extend_from_slice(&1u16.to_be_bytes());
        resp.extend_from_slice(&1u16.to_be_bytes());
        resp.extend_from_slice(&60u32.to_be_bytes());
        resp.extend_from_slice(&4u16.to_be_bytes());
        resp.extend_from_slice(&[128, 14, 226, 227]);

        // Answer 4: Real AAAA
        resp.extend_from_slice(&[0xC0, 0x0C]);
        resp.extend_from_slice(&28u16.to_be_bytes());
        resp.extend_from_slice(&1u16.to_be_bytes());
        resp.extend_from_slice(&60u32.to_be_bytes());
        resp.extend_from_slice(&16u16.to_be_bytes());
        let v6: Ipv6Addr = "2001:db8::1".parse().unwrap();
        resp.extend_from_slice(&v6.octets());

        let ips = parse_dns_response(&resp, txid);
        assert_eq!(
            ips,
            vec![
                IpAddr::V4("128.14.226.227".parse().unwrap()),
                IpAddr::V6(v6),
            ]
        );
        assert!(parse_dns_response(&resp, 0x9999).is_empty());
        let start = resp.len() - 16;
        resp[start..].copy_from_slice(&"2001:2::6".parse::<Ipv6Addr>().unwrap().octets());
        assert_eq!(parse_dns_response(&resp, txid), vec!["128.14.226.227".parse::<IpAddr>().unwrap()]);
    }

    #[tokio::test]
    async fn resolve_via_uplink_queries_mock_udp_dns_and_skips_fake_ip() {
        let dns_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let dns_addr = dns_sock.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let mut buf = [0u8; 512];
            if let Ok((n, from)) = dns_sock.recv_from(&mut buf).await {
                if n < 12 {
                    return;
                }
                let txid = &buf[0..2];
                let mut resp = Vec::new();
                resp.extend_from_slice(txid);
                resp.extend_from_slice(&0x8180u16.to_be_bytes());
                resp.extend_from_slice(&buf[4..6]); // QDCOUNT
                resp.extend_from_slice(&1u16.to_be_bytes()); // ANCOUNT=1
                resp.extend_from_slice(&0u32.to_be_bytes());
                resp.extend_from_slice(&buf[12..n]);
                resp.extend_from_slice(&[0xC0, 0x0C]);
                resp.extend_from_slice(&1u16.to_be_bytes());
                resp.extend_from_slice(&1u16.to_be_bytes());
                resp.extend_from_slice(&30u32.to_be_bytes());
                resp.extend_from_slice(&4u16.to_be_bytes());
                resp.extend_from_slice(&[203, 0, 113, 44]);
                let _ = dns_sock.send_to(&resp, from).await;
            }
        });

        let uplink = PhysicalUplink {
            iface_name: "lo".into(),
            v4_if_index: Some(1),
            v4_ip: Some(Ipv4Addr::LOCALHOST),
            v6_if_index: None,
            v6_ip: None,
            dns_servers: vec![dns_addr.ip()],
        };
        // Note: on Linux unprivileged `lo` SO_BINDTODEVICE returns EPERM unless root;
        // test encode/parse directly and also verify IP-literal Fake-IP rejection:
        assert!(resolve_via_uplink("198.18.0.2:4433", &uplink).await.is_err());
        assert_eq!(
            resolve_via_uplink("203.0.113.10:4433", &uplink).await.unwrap(),
            vec!["203.0.113.10:4433".parse().unwrap()]
        );
        // Only exercise socket binding if running with CAP_NET_RAW (e.g. root) on Linux:
        #[cfg(target_os = "linux")]
        if probe_linux_bind_device("lo") {
            let mut custom = uplink.clone();
            // We can't pass non-53 port to resolve_via_uplink directly, so test query_dns_once directly
            let ips = query_dns_once(dns_addr, "relay.test", 1, &custom).await;
            assert_eq!(ips, vec![IpAddr::V4("203.0.113.44".parse().unwrap())]);
            custom.v4_if_index = Some(1);
        }
        server_task.abort();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_proc_route_and_ipv6_route_parsing() {
        let route_table = "\
Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT
singbox_tun\t00000000\t00000000\t0001\t0\t0\t0\t00000080\t0\t0\t0
enp0s3\t00000000\t0100A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0
enp0s3\t0000A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0
lo\t00000000\t00000000\t0001\t0\t0\t0\t00000000\t0\t0\t0
wlan0\t00000000\t0101A8C0\t0002\t0\t0\t600\t00000000\t0\t0\t0
badshort\t00000000\t00000000\t0001\t0\t0\t0
";
        let v4_gws = parse_linux_proc_route(route_table);
        assert_eq!(
            v4_gws,
            vec![("singbox_tun".to_string(), 0), ("enp0s3".to_string(), 100)]
        );

        let v6_table = "\
00000000000000000000000000000000 00 00000000000000000000000000000000 00 00000000000000000000000000000000 ffffffff 00000001 00000000 00200201 lo
00000000000000000000000000000000 00 00000000000000000000000000000000 00 fe800000000000000000000000000001 00000064 00000001 00000000 00000003 enp0s3
00000000000000000000000000000000 01 00000000000000000000000000000000 00 00000000000000000000000000000000 00000001 00000001 00000000 00000001 singbox_tun
80000000000000000000000000000000 01 00000000000000000000000000000000 00 00000000000000000000000000000000 00000001 00000001 00000000 00000001 singbox_tun
fe800000000000000000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001 enp0s3
00000000000000000000000000000000 00 00000000000000000000000000000000 00 00000000000000000000000000000000 00000005 00000001 00000000 00200201 dummy0
";
        let v6_gws = parse_linux_proc_ipv6_route(v6_table);
        assert_eq!(
            v6_gws,
            vec![
                ("enp0s3".to_string(), 100),
                ("singbox_tun".to_string(), 1),
                ("singbox_tun".to_string(), 1),
            ]
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn resolv_conf_filters_stub_loopback_and_fake_ip_dns() {
        let systemd_resolved = "\
# Upstream DNS managed by systemd-resolved
nameserver 192.168.1.1
nameserver 2001:4860:4860::8888 ; ipv6 upstream
";
        let etc_resolv = "\
nameserver 127.0.0.53
nameserver 127.0.0.1
nameserver ::1
nameserver 198.18.0.2
nameserver 169.254.1.1
nameserver 192.168.1.1 # duplicate upstream
nameserver 8.8.8.8 # public fallback
";
        let mut out = Vec::new();
        parse_resolv_conf(systemd_resolved, &mut out);
        parse_resolv_conf(etc_resolv, &mut out);
        assert_eq!(
            out,
            vec![
                IpAddr::V4("192.168.1.1".parse().unwrap()),
                IpAddr::V6("2001:4860:4860::8888".parse().unwrap()),
                IpAddr::V4("8.8.8.8".parse().unwrap()),
            ]
        );
    }

    #[test]
    fn linux_select_tun_env_ignores_virtual_bridges_and_detects_singbox_tun() {
        assert!(is_virtual_non_uplink_name("lxcbr0"));
        assert!(is_virtual_non_uplink_name("incusbr0"));
        assert!(is_virtual_non_uplink_name("waydroid0"));
        assert!(is_virtual_non_uplink_name("sit0"));

        let mut lxc = adapter("lxcbr0", &["10.0.3.1"]);
        lxc.v4_if_index = Some(3);
        let mut incus = adapter("incusbr0", &["10.10.0.1"]);
        incus.v4_if_index = Some(4);
        let mut virbr = adapter("virbr0", &["192.168.122.1"]);
        virbr.v4_if_index = Some(5);
        let mut docker = adapter("docker0", &["172.17.0.1"]);
        docker.v4_if_index = Some(6);

        let mut tun = adapter("singbox_tun", &["172.19.0.1"]);
        tun.is_tun_type = true;
        tun.is_p2p = true;
        tun.has_v4_gateway = true;
        tun.v4_metric = 0;
        tun.v4_if_index = Some(10);

        let mut phys = adapter("enp3s0", &["192.168.1.50"]);
        phys.has_v4_gateway = true;
        phys.v4_metric = 100;
        phys.v4_if_index = Some(2);
        phys.dns_servers = vec!["192.168.1.1".parse().unwrap()];

        let adapters = vec![lxc, incus, virbr, docker, tun, phys];
        let env = select_tun_env(&adapters, &["172.19.0.1".parse().unwrap()]);
        assert!(env.tun_detected);
        assert_eq!(env.tun_iface.as_deref(), Some("singbox_tun"));
        assert_eq!(
            env.physical.as_ref().map(|p| p.iface_name.as_str()),
            Some("enp3s0")
        );
    }

    #[test]
    fn windows_teredo_and_iphttps_are_not_flagged_as_tun() {
        let mut teredo = adapter(
            "Teredo Tunneling Pseudo-Interface",
            &["2001:0:14c9:d502:c0c:d877:e4e5:1ab2", "fe80::1"],
        );
        teredo.description = "Microsoft Teredo Tunneling Adapter".into();
        teredo.is_tun_type = true;
        teredo.is_p2p = true;
        teredo.v4_if_index = None;
        teredo.v6_if_index = Some(15);

        let mut iphttps = adapter("iphttpsinterface", &["2001:db8::2", "fe80::2"]);
        iphttps.description = "Microsoft IP-HTTPS Platform Interface".into();
        iphttps.is_tun_type = true;
        iphttps.is_p2p = true;
        iphttps.v4_if_index = None;
        iphttps.v6_if_index = Some(16);

        let mut eth = adapter("以太网", &["192.168.2.196", "240e:369:811f::10"]);
        eth.v4_if_index = Some(20);
        eth.v6_if_index = Some(20);
        eth.has_v4_gateway = true;
        eth.has_v6_gateway = true;
        eth.v4_metric = 25;

        let env = select_tun_env(
            &[teredo.clone(), iphttps.clone(), eth.clone()],
            &["192.168.2.196".parse().unwrap()],
        );
        assert!(!env.tun_detected);
        assert_eq!(env.tun_iface, None);
        assert_eq!(env.status, "none");
        assert_eq!(env.physical.as_ref().map(|p| p.iface_name.as_str()), Some("以太网"));

        let mut wintun = adapter("Clash", &["198.18.0.1"]);
        wintun.description = "Wintun Userspace Tunnel".into();
        wintun.is_tun_type = true;
        wintun.is_p2p = true;
        wintun.has_v4_gateway = true;
        let env2 = select_tun_env(
            &[teredo, iphttps, wintun, eth],
            &["198.18.0.1".parse().unwrap()],
        );
        assert!(env2.tun_detected);
        assert_eq!(env2.tun_iface.as_deref(), Some("Clash"));
        assert_eq!(env2.status, "ready");
    }
}
