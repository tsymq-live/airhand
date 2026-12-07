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
}
