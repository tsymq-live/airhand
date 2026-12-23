use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};

use socket2::{Domain, Protocol, Socket, Type};
use tracing::{debug, warn};

pub const BUFFER: usize = 8 << 20;
const MIN_BUFFER: usize = 256 << 10;

pub fn bind_normal(addr: SocketAddr, dual: bool) -> io::Result<UdpSocket> {
    let s = Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
    if dual {
        s.set_only_v6(false)?;
    }
    s.bind(&addr.into())?;
    Ok(s.into())
}

pub fn bind(addr: SocketAddr, dual: bool) -> io::Result<UdpSocket> {
    let s = Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
    if dual {
        s.set_only_v6(false)?;
    }
    enlarge(|n| s.set_recv_buffer_size(n));
    enlarge(|n| s.set_send_buffer_size(n));
    s.bind(&addr.into())?;
    let (recv, send) = (
        s.recv_buffer_size().unwrap_or(0),
        s.send_buffer_size().unwrap_or(0),
    );
    debug!(%addr, recv, send, "UDP socket buffers");
    static WARNED: AtomicBool = AtomicBool::new(false);
    if recv.min(send) < BUFFER / 2 && !WARNED.swap(true, Ordering::Relaxed) {
        warn!(
            recv,
            send,
            "the system capped the UDP socket buffers (Linux: raise net.core.rmem_max and net.core.wmem_max to {BUFFER}); \
             high bitrates may drop packets"
        );
    }
    Ok(s.into())
}

#[cfg(feature = "client")]
#[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DarwinBindOpt {
    None,
    V4(u32),
    V6(u32),
}

#[cfg(feature = "client")]
#[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
fn darwin_bind_opt(
    is_ipv6_socket: bool,
    v4_if_index: Option<u32>,
    v6_if_index: Option<u32>,
) -> DarwinBindOpt {
    if is_ipv6_socket {
        match v6_if_index.or(v4_if_index).filter(|&i| i != 0) {
            Some(idx) => DarwinBindOpt::V6(idx),
            None => DarwinBindOpt::None,
        }
    } else {
        match v4_if_index.filter(|&i| i != 0) {
            Some(idx) => DarwinBindOpt::V4(idx),
            None => DarwinBindOpt::None,
        }
    }
}

#[cfg(feature = "client")]
#[cfg(windows)]
pub fn bind_on_uplink(
    peer: SocketAddr,
    uplink: &crate::bypass::PhysicalUplink,
) -> io::Result<UdpSocket> {
    bind_on_uplink_single(peer, uplink)
}

#[cfg(all(feature = "client", not(windows)))]
pub fn bind_on_uplink(
    peer: SocketAddr,
    uplink: &crate::bypass::PhysicalUplink,
) -> io::Result<UdpSocket> {
    let try_dual = uplink.v4_if_index.is_some()
        && uplink.v6_if_index.is_some()
        && (!cfg!(any(target_os = "macos", target_os = "ios"))
            || uplink.v4_if_index == uplink.v6_if_index);
    if try_dual
        && let Ok(sock) = bind_uplink_inner(
            (std::net::Ipv6Addr::UNSPECIFIED, 0).into(),
            true,
            uplink.v4_if_index,
            uplink.v6_if_index,
            &uplink.iface_name,
        )
    {
        return Ok(sock);
    }

    if peer.is_ipv6() {
        if uplink.v6_if_index.is_some() {
            return bind_uplink_inner(
                (std::net::Ipv6Addr::UNSPECIFIED, 0).into(),
                false,
                None,
                uplink.v6_if_index,
                &uplink.iface_name,
            );
        }
        return Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "physical uplink has no IPv6 interface index",
        ));
    }

    if uplink.v4_if_index.is_some() {
        bind_uplink_inner(
            (std::net::Ipv4Addr::UNSPECIFIED, 0).into(),
            false,
            uplink.v4_if_index,
            None,
            &uplink.iface_name,
        )
    } else if uplink.v6_if_index.is_some() {
        bind_uplink_inner(
            (std::net::Ipv6Addr::UNSPECIFIED, 0).into(),
            false,
            None,
            uplink.v6_if_index,
            &uplink.iface_name,
        )
    } else {
        Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "physical uplink has no interface index",
        ))
    }
}

#[cfg(feature = "client")]
pub fn bind_on_uplink_single(
    peer: SocketAddr,
    uplink: &crate::bypass::PhysicalUplink,
) -> io::Result<UdpSocket> {
    #[cfg(windows)]
    return bind_source(peer.ip().to_canonical().is_ipv6(), uplink, 0);
    #[cfg(not(windows))]
    if peer.is_ipv6() {
        if uplink.v6_if_index.is_some() {
            bind_uplink_inner(
                (std::net::Ipv6Addr::UNSPECIFIED, 0).into(),
                false,
                None,
                uplink.v6_if_index,
                &uplink.iface_name,
            )
        } else {
            Err(io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                "physical uplink has no IPv6 interface index",
            ))
        }
    } else if uplink.v4_if_index.is_some() {
        bind_uplink_inner(
            (std::net::Ipv4Addr::UNSPECIFIED, 0).into(),
            false,
            uplink.v4_if_index,
            None,
            &uplink.iface_name,
        )
    } else {
        Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "physical uplink has no IPv4 interface index",
        ))
    }
}

#[cfg(all(feature = "client", windows))]
pub(crate) fn bind_source(
    v6: bool,
    up: &crate::bypass::PhysicalUplink,
    port: u16,
) -> io::Result<UdpSocket> {
    let missing = || {
        io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "no preferred address on physical interface",
        )
    };
    if v6 {
        let (ip, idx) = up.v6_ip.zip(up.v6_if_index).ok_or_else(missing)?;
        bind_uplink_inner((ip, port).into(), false, None, Some(idx), &up.iface_name)
    } else {
        let (ip, idx) = up.v4_ip.zip(up.v4_if_index).ok_or_else(missing)?;
        bind_uplink_inner((ip, port).into(), false, Some(idx), None, &up.iface_name)
    }
}

#[cfg(feature = "client")]
fn bind_uplink_inner(
    addr: SocketAddr,
    dual: bool,
    v4_if_index: Option<u32>,
    v6_if_index: Option<u32>,
    iface_name: &str,
) -> io::Result<UdpSocket> {
    let s = Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
    if dual {
        s.set_only_v6(false)?;
    }
    #[cfg(windows)]
    if addr.is_ipv6() && !dual {
        s.set_only_v6(true)?;
    }
    bind_socket_to_iface(&s, addr.is_ipv6(), v4_if_index, v6_if_index, iface_name)?;
    enlarge(|n| s.set_recv_buffer_size(n));
    enlarge(|n| s.set_send_buffer_size(n));
    s.bind(&addr.into())?;
    Ok(s.into())
}

#[cfg(all(feature = "client", windows))]
fn bind_socket_to_iface(
    s: &Socket,
    _is_ipv6_socket: bool,
    v4_if_index: Option<u32>,
    v6_if_index: Option<u32>,
    _iface_name: &str,
) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        IPPROTO_IP, IPPROTO_IPV6, SOCKET_ERROR, setsockopt,
    };
    const IP_UNICAST_IF: i32 = 31;
    const IPV6_UNICAST_IF: i32 = 31;

    let raw = s.as_raw_socket() as _;
    if let Some(idx) = v4_if_index {
        let be = idx.to_be();
        let rc = unsafe {
            setsockopt(
                raw,
                IPPROTO_IP as i32,
                IP_UNICAST_IF,
                (&be as *const u32).cast(),
                std::mem::size_of::<u32>() as i32,
            )
        };
        if rc == SOCKET_ERROR {
            return Err(io::Error::last_os_error());
        }
    }
    if let Some(idx) = v6_if_index {
        let rc = unsafe {
            setsockopt(
                raw,
                IPPROTO_IPV6 as i32,
                IPV6_UNICAST_IF,
                (&idx as *const u32).cast(),
                std::mem::size_of::<u32>() as i32,
            )
        };
        if rc == SOCKET_ERROR {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(all(feature = "client", any(target_os = "macos", target_os = "ios")))]
fn bind_socket_to_iface(
    s: &Socket,
    is_ipv6_socket: bool,
    v4_if_index: Option<u32>,
    v6_if_index: Option<u32>,
    _iface_name: &str,
) -> io::Result<()> {
    use std::num::NonZeroU32;
    match darwin_bind_opt(is_ipv6_socket, v4_if_index, v6_if_index) {
        DarwinBindOpt::V4(idx) => {
            if let Some(nz) = NonZeroU32::new(idx) {
                s.bind_device_by_index_v4(Some(nz))?;
            }
        }
        DarwinBindOpt::V6(idx) => {
            if let Some(nz) = NonZeroU32::new(idx) {
                s.bind_device_by_index_v6(Some(nz))?;
            }
        }
        DarwinBindOpt::None => {}
    }
    Ok(())
}

#[cfg(all(feature = "client", target_os = "linux"))]
fn bind_socket_to_iface(
    s: &Socket,
    _is_ipv6_socket: bool,
    _v4_if_index: Option<u32>,
    _v6_if_index: Option<u32>,
    iface_name: &str,
) -> io::Result<()> {
    s.bind_device(Some(iface_name.as_bytes()))
}

#[cfg(all(
    feature = "client",
    not(any(windows, target_os = "macos", target_os = "ios", target_os = "linux"))
))]
fn bind_socket_to_iface(
    _s: &Socket,
    _is_ipv6_socket: bool,
    _v4_if_index: Option<u32>,
    _v6_if_index: Option<u32>,
    _iface_name: &str,
) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "physical interface binding unsupported on this OS",
    ))
}

fn enlarge(set: impl Fn(usize) -> io::Result<()>) {
    let mut n = BUFFER;
    while n >= MIN_BUFFER && set(n).is_err() {
        n /= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffers_are_enlarged() {
        let s = bind((std::net::Ipv4Addr::LOCALHOST, 0).into(), false).unwrap();
        let r = socket2::SockRef::from(&s);
        assert!(r.recv_buffer_size().unwrap() >= MIN_BUFFER.min(200 << 10));
        assert!(s.local_addr().unwrap().port() != 0);
    }

    #[cfg(feature = "client")]
    #[test]
    fn darwin_bind_opt_uses_only_v6_for_ipv6_and_dual_stack_sockets() {
        // Dual-stack or IPv6-only socket (AF_INET6) must only set IPV6_BOUND_IF, never IP_BOUND_IF.
        assert_eq!(
            darwin_bind_opt(true, Some(11), Some(11)),
            DarwinBindOpt::V6(11)
        );
        assert_eq!(darwin_bind_opt(true, Some(11), None), DarwinBindOpt::V6(11));
        assert_eq!(darwin_bind_opt(true, None, Some(15)), DarwinBindOpt::V6(15));
        assert_eq!(darwin_bind_opt(true, Some(0), Some(0)), DarwinBindOpt::None);

        // IPv4-only socket (AF_INET) must only set IP_BOUND_IF.
        assert_eq!(
            darwin_bind_opt(false, Some(11), Some(11)),
            DarwinBindOpt::V4(11)
        );
        assert_eq!(darwin_bind_opt(false, None, Some(11)), DarwinBindOpt::None);
        assert_eq!(
            darwin_bind_opt(false, Some(0), Some(11)),
            DarwinBindOpt::None
        );
    }

    #[cfg(all(feature = "client", target_os = "linux"))]
    #[test]
    fn bind_on_uplink_works_on_real_linux_interface() {
        let Ok(ifaces) = if_addrs::get_if_addrs() else {
            return;
        };
        let matching: Vec<_> = ifaces
            .into_iter()
            .filter(|iface| {
                let ip = iface.addr.ip();
                !iface.is_loopback()
                    && !ip.is_loopback()
                    && !crate::bypass::is_virtual_non_uplink_name(&iface.name)
                    && !crate::bypass::is_fake_or_tun_ip(ip)
                    && std::fs::read_to_string(format!("/sys/class/net/{}/operstate", iface.name))
                        .map(|s| {
                            let s = s.trim();
                            s == "up" || s == "unknown"
                        })
                        .unwrap_or(true)
            })
            .collect();

        let Some(first) = matching
            .iter()
            .find(|i| i.addr.ip().is_ipv4())
            .or_else(|| matching.first())
        else {
            return;
        };
        let iface_name = first.name.clone();

        // Skip cleanly in unprivileged containers/kernels < 5.7 lacking SO_BINDTODEVICE
        let Ok(probe) = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)) else {
            return;
        };
        if probe.bind_device(Some(iface_name.as_bytes())).is_err() {
            return;
        }
        drop(probe);

        let mut v4_ip = None;
        let mut v6_ip = None;
        for iface in matching.iter().filter(|i| i.name == iface_name) {
            match iface.addr.ip() {
                std::net::IpAddr::V4(v4) if v4_ip.is_none() => v4_ip = Some(v4),
                std::net::IpAddr::V6(v6) if v6_ip.is_none() => v6_ip = Some(v6),
                _ => {}
            }
        }

        let uplink = crate::bypass::PhysicalUplink {
            iface_name,
            v4_if_index: v4_ip.map(|_| 1),
            v4_ip,
            v6_if_index: v6_ip.map(|_| 1),
            v6_ip,
            dns_servers: vec![],
        };
        let peer: SocketAddr = if v4_ip.is_some() {
            "128.14.226.227:4433".parse().unwrap()
        } else {
            "[2001:db8::1]:4433".parse().unwrap()
        };
        let sock = bind_on_uplink(peer, &uplink)
            .expect("bind_on_uplink should succeed when SO_BINDTODEVICE is permitted");
        assert_ne!(sock.local_addr().unwrap().port(), 0);

        let single = bind_on_uplink_single(peer, &uplink)
            .expect("bind_on_uplink_single should bind matching family");
        assert_eq!(single.local_addr().unwrap().is_ipv6(), peer.is_ipv6());
    }
}
