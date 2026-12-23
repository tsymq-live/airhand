// Quinn expects one port and IPv4-mapped peers on a dual-stack endpoint.
// Keep native Winsock handles so each family has its own source and interface.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(windows)]
pub(super) fn bind(
    peer: SocketAddr,
    up: &crate::bypass::PhysicalUplink,
    runtime: &Arc<dyn Runtime>,
) -> io::Result<Arc<dyn AsyncUdpSocket>> {
    let v6 = peer.ip().to_canonical().is_ipv6();
    let first = crate::udp::bind_source(v6, up, 0)?;
    let local = first.local_addr()?;
    let second = crate::udp::bind_source(!v6, up, local.port());
    let first = runtime.wrap_udp_socket(first)?;
    let second = match second.and_then(|s| runtime.wrap_udp_socket(s)) {
        Ok(s) => s,
        Err(e) => {
            tracing::info!(%local, %e, "physical UDP limited to one family");
            return Ok(first);
        }
    };
    tracing::info!(%local, other=?second.local_addr(), iface=%up.iface_name, "physical UDP bound");
    let pair = if v6 { [second, first] } else { [first, second] };
    Ok(Arc::new(Split::new(pair)))
}

#[derive(Debug)]
struct Split {
    sockets: [Arc<dyn AsyncUdpSocket>; 2],
    next: AtomicBool,
    blocked_v6: Arc<AtomicBool>,
}

impl Split {
    fn new(sockets: [Arc<dyn AsyncUdpSocket>; 2]) -> Self {
        Self {
            sockets,
            next: AtomicBool::new(false),
            blocked_v6: Arc::default(),
        }
    }
}

#[derive(Debug)]
struct Writers {
    pollers: [Pin<Box<dyn UdpPoller>>; 2],
    blocked_v6: Arc<AtomicBool>,
}

impl UdpPoller for Writers {
    fn poll_writable(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
        let idx = self.blocked_v6.load(Ordering::Relaxed) as usize;
        self.pollers[idx].as_mut().poll_writable(cx)
    }
}

impl AsyncUdpSocket for Split {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Writers {
            pollers: self.sockets.clone().map(|s| s.create_io_poller()),
            blocked_v6: self.blocked_v6.clone(),
        })
    }

    fn try_send(&self, tx: &Transmit) -> io::Result<()> {
        let destination = super::super::canonical(tx.destination);
        let v6 = destination.is_ipv6();
        let result = self.sockets[v6 as usize].try_send(&Transmit {
            destination,
            src_ip: None,
            ..*tx
        });
        if result
            .as_ref()
            .is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock)
        {
            self.blocked_v6.store(v6, Ordering::Relaxed);
        }
        result
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok((Ipv6Addr::UNSPECIFIED, self.sockets[0].local_addr()?.port()).into())
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let first = self.next.fetch_xor(true, Ordering::Relaxed);
        for v6 in [first, !first] {
            if let Poll::Ready(result) = self.sockets[v6 as usize].poll_recv(cx, bufs, meta) {
                let n = result?;
                for m in &mut meta[..n] {
                    if let SocketAddr::V4(a) = m.addr {
                        m.addr = (a.ip().to_ipv6_mapped(), a.port()).into();
                    }
                }
                return Poll::Ready(Ok(n));
            }
        }
        Poll::Pending
    }

    fn max_transmit_segments(&self) -> usize {
        self.sockets[0]
            .max_transmit_segments()
            .min(self.sockets[1].max_transmit_segments())
    }
    fn max_receive_segments(&self) -> usize {
        self.sockets[0]
            .max_receive_segments()
            .min(self.sockets[1].max_receive_segments())
    }
    fn may_fragment(&self) -> bool {
        self.sockets.iter().any(|s| s.may_fragment())
    }
}

#[tokio::test]
async fn native_families_share_port_and_round_trip() -> io::Result<()> {
    let rt = quinn::default_runtime().unwrap();
    let a = std::net::UdpSocket::bind("127.0.0.1:0")?;
    let port = a.local_addr()?.port();
    let b = std::net::UdpSocket::bind((Ipv6Addr::LOCALHOST, port))?;
    let socket = Arc::new(Split::new([rt.wrap_udp_socket(a)?, rt.wrap_udp_socket(b)?]));
    let mut writer = socket.clone().create_io_poller();
    tokio::time::timeout(Duration::from_secs(3), async {
        for ip in [Ipv4Addr::LOCALHOST.to_ipv6_mapped(), Ipv6Addr::LOCALHOST] {
            let destination = (ip, port).into();
            std::future::poll_fn(|cx| writer.as_mut().poll_writable(cx)).await?;
            socket.try_send(&Transmit {
                destination,
                contents: b"test",
                ecn: None,
                segment_size: None,
                src_ip: None,
            })?;
            let mut bytes = [0; 64];
            let mut meta = [RecvMeta::default()];
            let n = std::future::poll_fn(|cx| {
                socket.poll_recv(cx, &mut [IoSliceMut::new(&mut bytes)], &mut meta)
            })
            .await?;
            assert_eq!(n, 1);
            assert_eq!(meta[0].addr, destination);
            assert_eq!(&bytes[..meta[0].len], b"test");
        }
        Ok::<_, io::Error>(())
    })
    .await?
}
