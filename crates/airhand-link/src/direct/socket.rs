use std::io::{self, IoSliceMut};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, Runtime, UdpPoller};

const PUNCH: [u8; 4] = [0, b'a', b'h', b'p'];

#[derive(Debug)]
struct PunchSocket {
    inner: Arc<dyn AsyncUdpSocket>,
    #[cfg(feature = "test-hooks")]
    only_to: std::sync::Mutex<Option<SocketAddr>>,
}

impl AsyncUdpSocket for PunchSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.inner.clone().create_io_poller()
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        #[cfg(feature = "test-hooks")]
        if self
            .only_to
            .lock()
            .unwrap()
            .is_some_and(|a| super::canonical(a) != super::canonical(transmit.destination))
        {
            return Ok(());
        }
        self.inner.try_send(transmit)
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        self.inner.poll_recv(cx, bufs, meta)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn max_transmit_segments(&self) -> usize {
        self.inner.max_transmit_segments()
    }

    fn max_receive_segments(&self) -> usize {
        self.inner.max_receive_segments()
    }

    fn may_fragment(&self) -> bool {
        self.inner.may_fragment()
    }
}

#[derive(Clone, Debug)]
pub struct Punch(Option<Arc<PunchSocket>>);

impl Punch {
    pub(crate) fn noop() -> Self {
        Self(None)
    }

    pub(crate) fn send(&self, to: SocketAddr) {
        let Some(sock) = &self.0 else {
            return;
        };
        let to = match (to, sock.local_addr()) {
            (SocketAddr::V4(v4), Ok(SocketAddr::V6(_))) => {
                SocketAddr::new(v4.ip().to_ipv6_mapped().into(), v4.port())
            }
            _ => to,
        };
        let _ = sock.try_send(&Transmit {
            destination: to,
            ecn: None,
            contents: &PUNCH,
            segment_size: None,
            src_ip: None,
        });
    }

    #[cfg(feature = "test-hooks")]
    pub fn only_to(&self, addr: Option<SocketAddr>) {
        if let Some(sock) = &self.0 {
            *sock.only_to.lock().unwrap() = addr;
        }
    }
}

pub(crate) type Bound = (Arc<dyn AsyncUdpSocket>, Punch, Arc<dyn Runtime>);

pub(crate) fn bind(peer: SocketAddr) -> io::Result<Bound> {
    let runtime =
        quinn::default_runtime().ok_or_else(|| io::Error::other("no async runtime found"))?;
    let socket = crate::udp::bind((Ipv6Addr::UNSPECIFIED, 0).into(), true).or_else(|_| {
        let any: SocketAddr = if peer.is_ipv6() {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        };
        crate::udp::bind(any, false)
    })?;
    let socket = Arc::new(PunchSocket {
        inner: runtime.wrap_udp_socket(socket)?,
        #[cfg(feature = "test-hooks")]
        only_to: Default::default(),
    });
    Ok((socket.clone(), Punch(Some(socket)), runtime))
}
