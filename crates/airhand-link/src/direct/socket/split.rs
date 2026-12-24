// One QUIC endpoint, one shared port, distinct native sockets pinned to each source.
// Only discovery packets fan out. Never duplicate application or signaling data.
use super::*;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;
use tokio::io::Interest;

#[cfg(windows)]
mod win_send;

const PATH_IDLE: Duration = Duration::from_secs(30);

#[cfg(windows)]
pub(super) fn bind(peer: SocketAddr, up: &crate::bypass::PhysicalUplink) -> io::Result<Arc<Split>> {
    use crate::bypass::{collect_adapters, probe_sources};
    let first_v6 = peer.ip().to_canonical().is_ipv6();
    let mut paths = Vec::<Path>::new();
    let mut port = 0;
    // Bound both memory (socket buffers) and the number of probes per peer.
    for source in probe_sources(up, &collect_adapters()) {
        for v6 in [first_v6, !first_v6] {
            let (ip, index) = if v6 {
                (source.v6_ip.map(IpAddr::V6), source.v6_if_index)
            } else {
                (source.v4_ip.map(IpAddr::V4), source.v4_if_index)
            };
            let (Some(ip), Some(index)) = (ip, index) else {
                continue;
            };
            if paths.iter().any(|p| p.ip == ip)
                || paths.iter().filter(|p| p.ip.is_ipv6() == v6).count() >= 4
            {
                continue;
            }
            match crate::udp::bind_source(v6, &source, port).and_then(|s| Path::new(s, index)) {
                Ok(path) => {
                    port = path.io.local_addr()?.port();
                    tracing::info!(%ip,port,index,iface=%source.iface_name,"physical UDP bound");
                    paths.push(path);
                }
                Err(e) => tracing::warn!(%ip,port,index,%e,"physical source bind failed"),
            }
        }
    }
    Ok(Arc::new(Split::new(paths)?))
}

#[cfg(windows)]
pub(super) fn bind_v6_source(up: &crate::bypass::PhysicalUplink) -> io::Result<Arc<Split>> {
    let index = up.v6_if_index.ok_or(io::ErrorKind::AddrNotAvailable)?;
    let sock = crate::udp::bind_source(true, up, 0)?;
    Ok(Arc::new(Split::new(vec![Path::new(sock, index)?])?))
}

#[derive(Debug)]
struct Path {
    ip: IpAddr,
    #[cfg(windows)]
    index: u32,
    io: tokio::net::UdpSocket,
    state: quinn::udp::UdpSocketState,
    pktinfo: AtomicBool,
    errors: AtomicUsize,
    punch_tx: AtomicUsize,
    punch_rx: AtomicUsize,
    punch_failed: AtomicUsize,
}

impl Path {
    fn new(sock: std::net::UdpSocket, _index: u32) -> io::Result<Self> {
        Ok(Self {
            ip: sock.local_addr()?.ip(),
            #[cfg(windows)]
            index: _index,
            state: quinn::udp::UdpSocketState::new((&sock).into())?,
            io: tokio::net::UdpSocket::from_std(sock)?,
            pktinfo: AtomicBool::new(true),
            errors: AtomicUsize::new(0),
            punch_tx: AtomicUsize::new(0),
            punch_rx: AtomicUsize::new(0),
            punch_failed: AtomicUsize::new(0),
        })
    }

    fn send_packet(&self, packet: &Transmit) -> io::Result<()> {
        #[cfg(windows)]
        if let Some(IpAddr::V6(ip)) = packet.src_ip {
            return win_send::send(self, ip, packet);
        }
        self.state.try_send((&self.io).into(), packet)
    }

    fn send(&self, tx: &Transmit) -> io::Result<()> {
        // A provider that rejects per-packet metadata still has the source
        // address and IP_UNICAST_IF/IPV6_UNICAST_IF pinned at bind time.
        let mut packet = Transmit {
            src_ip: self.pktinfo.load(Ordering::Relaxed).then_some(self.ip),
            ..*tx
        };
        let mut result = self.send_packet(&packet);
        if packet.src_ip.is_some()
            && result
                .as_ref()
                .is_err_and(|e| matches!(e.raw_os_error(), Some(10022 | 10042 | 10045)))
        {
            packet.src_ip = None;
            result = self.state.try_send((&self.io).into(), &packet);
            if result.is_ok() && self.pktinfo.swap(false, Ordering::Relaxed) {
                tracing::info!(src=%self.ip,"Windows rejected packet info; retaining socket source and interface binding");
            }
        }
        if let Err(e) = &result
            && e.kind() != io::ErrorKind::WouldBlock
        {
            let n = self.errors.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            if n.is_power_of_two() {
                tracing::warn!(src=%self.ip,dst=%tx.destination,bytes=tx.contents.len(),code=?e.raw_os_error(),count=n,%e,"physical UDP send failed");
            }
        }
        result
    }
}

#[cfg(windows)]
fn route_metric(path: &Path, dst: IpAddr) -> Option<u32> {
    use windows_sys::Win32::{
        NetworkManagement::IpHelper::{GetBestRoute2, MIB_IPFORWARD_ROW2},
        Networking::WinSock::SOCKADDR_INET,
    };
    let addr = socket2::SockAddr::from(SocketAddr::new(dst, 0));
    let src = socket2::SockAddr::from(SocketAddr::new(path.ip, 0));
    let mut route = MIB_IPFORWARD_ROW2::default();
    let mut best = SOCKADDR_INET::default();
    // Both inputs are initialized sockaddr_storage values of the same family.
    // The pointers remain valid for the duration of the synchronous call.
    let code = unsafe {
        GetBestRoute2(
            std::ptr::null(),
            path.index,
            src.as_ptr().cast(),
            addr.as_ptr().cast(),
            0,
            &mut route,
            &mut best,
        )
    };
    tracing::info!(src=%path.ip,%dst,index=path.index,code,metric=route.Metric,"physical route lookup");
    (code == 0 && route.InterfaceIndex == path.index).then_some(route.Metric)
}

#[derive(Debug)]
pub(super) struct Split {
    paths: Vec<Path>,
    local: SocketAddr,
    next: AtomicUsize,
    blocked: AtomicUsize,
    routes: Mutex<HashMap<IpAddr, (Instant, usize)>>,
    replies: Mutex<HashMap<SocketAddr, (Instant, usize)>>,
}

impl Split {
    fn new(paths: Vec<Path>) -> io::Result<Self> {
        let first = paths
            .first()
            .ok_or(io::ErrorKind::AddrNotAvailable)?
            .io
            .local_addr()?;
        let local = if paths.iter().any(|p| p.ip.is_ipv6() != first.is_ipv6()) {
            (Ipv6Addr::UNSPECIFIED, first.port()).into()
        } else {
            first
        };
        Ok(Self {
            paths,
            local,
            next: AtomicUsize::new(0),
            blocked: AtomicUsize::new(0),
            routes: Mutex::default(),
            replies: Mutex::default(),
        })
    }

    pub(super) fn sources(&self) -> Vec<IpAddr> {
        self.paths.iter().map(|p| p.ip).collect()
    }

    // Probes use the nonblocking socket directly, including before Tokio's
    // first writable notification. Each reflector nonce belongs to one source.
    pub(super) fn probe(&self, to: SocketAddr, contents: &[u8], source: Option<IpAddr>) {
        let destination = super::super::canonical(to);
        for path in &self.paths {
            if path.ip.is_ipv4() != destination.is_ipv4() || source.is_some_and(|s| s != path.ip) {
                continue;
            }
            let tx = Transmit {
                destination,
                src_ip: None,
                contents,
                ecn: None,
                segment_size: None,
            };
            let result = path.send(&tx);
            if contents.starts_with(&PUNCH_MAGIC) {
                let counter = if result.is_ok() {
                    &path.punch_tx
                } else {
                    &path.punch_failed
                };
                counter.fetch_add(1, Ordering::Relaxed);
            }
            if let Err(e) = result
                && e.kind() == io::ErrorKind::WouldBlock
            {
                tracing::debug!(%destination,src=%path.ip,"physical probe would block");
            }
        }
    }

    // Cumulative per bound source, because simultaneous offers may share a socket.
    pub(super) fn log_punch_totals(&self) {
        for path in &self.paths {
            let family = if path.ip.is_ipv6() { "IPv6" } else { "IPv4" };
            tracing::info!(family, src=%path.ip, port=self.local.port(),
                sent=path.punch_tx.load(Ordering::Relaxed),
                received=path.punch_rx.load(Ordering::Relaxed),
                send_failed=path.punch_failed.load(Ordering::Relaxed),
                pktinfo=path.pktinfo.load(Ordering::Relaxed),
                "physical punch socket totals");
        }
    }

    // Called only after PunchSocket has matched a live session token.
    pub(super) fn remember(&self, peer: SocketAddr, src: IpAddr) {
        let Some(i) = self.paths.iter().position(|p| p.ip == src) else {
            return;
        };
        self.paths[i].punch_rx.fetch_add(1, Ordering::Relaxed);
        let mut replies = self.replies.lock().unwrap();
        if replies.len() >= 256 {
            replies.retain(|_, (t, _)| t.elapsed() < PATH_IDLE);
        }
        if replies.len() >= 256 && !replies.contains_key(&peer) {
            return;
        }
        if let Some((t, old)) = replies.get_mut(&peer)
            && t.elapsed() < PATH_IDLE
        {
            if *old == i {
                *t = Instant::now();
            }
            return;
        }
        tracing::info!(%src,%peer,"physical punch received");
        replies.insert(peer, (Instant::now(), i));
    }

    fn choose(&self, dst: SocketAddr, src: Option<IpAddr>) -> Option<usize> {
        if let Some(ip) = src.map(|i| i.to_canonical())
            && ip.is_ipv4() == dst.is_ipv4()
            && let Some(i) = self.paths.iter().position(|p| p.ip == ip)
        {
            return Some(i);
        }
        // Outgoing Quinn connections may have no local_ip. Do not switch
        // a busy flow back to the default NIC when punching has stopped.
        if let Some((t, i)) = self.replies.lock().unwrap().get_mut(&dst)
            && t.elapsed() < PATH_IDLE
        {
            *t = Instant::now();
            return Some(*i);
        }
        let mut routes = self.routes.lock().unwrap();
        if let Some(&(t, i)) = routes.get(&dst.ip())
            && t.elapsed() < PATH_IDLE
        {
            return Some(i);
        }
        let (i, _) = self
            .paths
            .iter()
            .enumerate()
            .filter(|(_, p)| p.ip.is_ipv4() == dst.is_ipv4())
            .min_by_key(|(_, p)| {
                #[cfg(windows)]
                {
                    route_metric(p, dst.ip()).unwrap_or(u32::MAX)
                }
                #[cfg(not(windows))]
                {
                    let _ = p;
                    0
                }
            })?;
        if routes.len() >= 128 {
            routes.clear();
        }
        routes.insert(dst.ip(), (Instant::now(), i));
        Some(i)
    }
}

// Tokio poll_send_ready remembers only the last waker. Give every Quinn
// connection its own writable future, even when they share the same socket.
struct Writers {
    pool: Arc<Split>,
    waiting: Option<Pin<Box<dyn Future<Output = io::Result<()>> + Send + Sync>>>,
}

impl std::fmt::Debug for Writers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Writers").finish_non_exhaustive()
    }
}

impl UdpPoller for Writers {
    fn poll_writable(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let wait = this.waiting.get_or_insert_with(|| {
            let pool = this.pool.clone();
            let index = pool.blocked.load(Ordering::Relaxed);
            Box::pin(async move { pool.paths[index].io.writable().await })
        });
        let result = std::task::ready!(wait.as_mut().poll(cx));
        this.waiting = None;
        Poll::Ready(result)
    }
}

impl AsyncUdpSocket for Split {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Writers {
            pool: self,
            waiting: None,
        })
    }
    fn try_send(&self, tx: &Transmit) -> io::Result<()> {
        let destination = super::super::canonical(tx.destination);
        let Some(i) = self.choose(destination, tx.src_ip) else {
            return Err(io::ErrorKind::AddrNotAvailable.into());
        };
        let p = &self.paths[i];
        let packet = Transmit { destination, ..*tx };
        let mut writer = i;
        let mut result = p.io.try_io(Interest::WRITABLE, || p.send(&packet));
        // Retry only a definite local routing failure. Never replay an
        // accepted packet, an MTU probe, or a reply pinned to a local IP.
        if tx.src_ip.is_none()
            && result
                .as_ref()
                .is_err_and(|e| matches!(e.raw_os_error(), Some(10049 | 10050 | 10051 | 10065)))
        {
            for (j, other) in self.paths.iter().enumerate() {
                if j == i || other.ip.is_ipv4() != destination.is_ipv4() {
                    continue;
                }
                writer = j;
                result = other.io.try_io(Interest::WRITABLE, || other.send(&packet));
                if result.is_ok() {
                    self.replies.lock().unwrap().remove(&destination);
                    self.routes
                        .lock()
                        .unwrap()
                        .insert(destination.ip(), (Instant::now(), j));
                    break;
                }
            }
        }
        match result {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                self.blocked.store(writer, Ordering::Relaxed);
                Err(e)
            }
            // Match Quinn's UDP policy: a failed path/MTU probe must not kill the endpoint.
            _ => Ok(()),
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local)
    }
    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let first = self.next.fetch_add(1, Ordering::Relaxed);
        for offset in 0..self.paths.len() {
            let p = &self.paths[first.wrapping_add(offset) % self.paths.len()];
            loop {
                match p.io.poll_recv_ready(cx) {
                    Poll::Pending => break,
                    Poll::Ready(r) => r?,
                }
                match p.io.try_io(Interest::READABLE, || {
                    p.state.recv((&p.io).into(), bufs, meta)
                }) {
                    Ok(n) => {
                        for m in &mut meta[..n] {
                            m.dst_ip = Some(p.ip);
                            if self.local.is_ipv6()
                                && let SocketAddr::V4(a) = m.addr
                            {
                                m.addr = (a.ip().to_ipv6_mapped(), a.port()).into();
                            }
                        }
                        return Poll::Ready(Ok(n));
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                    // A per-peer ICMP error must not tear down all NICs.
                    Err(e) if matches!(e.raw_os_error(), Some(10054 | 10040 | 10052)) => {
                        tracing::debug!(src=%p.ip,%e,"discarding UDP receive error");
                        cx.waker().wake_by_ref();
                        break;
                    }
                    Err(e) => return Poll::Ready(Err(e)),
                }
            }
        }
        Poll::Pending
    }
    fn max_transmit_segments(&self) -> usize {
        self.paths
            .iter()
            .map(|p| p.state.max_gso_segments())
            .min()
            .unwrap_or(1)
    }
    fn max_receive_segments(&self) -> usize {
        self.paths
            .iter()
            .map(|p| p.state.gro_segments())
            .min()
            .unwrap_or(1)
    }
    fn may_fragment(&self) -> bool {
        self.paths.iter().any(|p| p.state.may_fragment())
    }
}
#[tokio::test]
async fn native_families_share_port_and_round_trip() -> io::Result<()> {
    let a = std::net::UdpSocket::bind("127.0.0.1:0")?;
    let port = a.local_addr()?.port();
    let b = std::net::UdpSocket::bind((Ipv6Addr::LOCALHOST, port))?;
    let socket = Arc::new(Split::new(vec![Path::new(a, 1)?, Path::new(b, 1)?])?);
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

#[cfg(target_os = "linux")]
#[tokio::test]
async fn multiple_sources_probe_separately_and_select_by_valid_reply() -> io::Result<()> {
    let a = std::net::UdpSocket::bind("127.0.0.1:0")?;
    let port = a.local_addr()?.port();
    let b = std::net::UdpSocket::bind((Ipv4Addr::new(127, 0, 0, 2), port))?;
    let primary = a.local_addr()?;
    let alternate = b.local_addr()?;
    let pool = Arc::new(Split::new(vec![Path::new(a, 1)?, Path::new(b, 2)?])?);
    let (socket, punch) = super::wrap_inner(pool.clone(), None)?;
    punch.socket.as_ref().unwrap().mux.lock().unwrap().physical = Some(pool.clone());
    let peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
    let target = peer.local_addr()?;
    let token = [7; 16];
    let (mut events, _guard) = punch.register(token);
    let (invalid, len) = PunchPacket::ping([8; 16], 2).encode();
    assert!(punch.socket.as_ref().unwrap().handle_control_datagram(
        &invalid[..len],
        target,
        Some(primary.ip()),
    ));
    assert!(pool.replies.lock().unwrap().is_empty());
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut buf = [0; 128];
        punch.send_punch(target, &PunchPacket::ping(token, 1));
        let mut sources = [
            peer.recv_from(&mut buf).await?.1,
            peer.recv_from(&mut buf).await?.1,
        ];
        sources.sort();
        assert_eq!(sources, [primary, alternate]);

        let (bytes, len) = PunchPacket::ping(token, 2).encode();
        peer.send_to(&bytes[..len], alternate).await?;
        let mut meta = [RecvMeta::default()];
        let receive = std::future::poll_fn(|cx| {
            socket.poll_recv(cx, &mut [IoSliceMut::new(&mut buf)], &mut meta)
        });
        tokio::select! {
            result = receive => panic!("control packets leaked to QUIC: {result:?}"),
            event = events.recv() => assert_eq!(event.unwrap().from, target),
        }
        assert_eq!(pool.choose(target, None), Some(1));
        assert_eq!(pool.choose(target, Some(primary.ip())), Some(0));
        pool.probe(target, b"reflect", Some(primary.ip()));
        assert_eq!(peer.recv_from(&mut buf).await?.1, primary);
        assert_eq!(pool.paths[0].punch_tx.load(Ordering::Relaxed), 1);
        assert_eq!(pool.paths[1].punch_tx.load(Ordering::Relaxed), 1);
        assert_eq!(pool.paths[0].punch_rx.load(Ordering::Relaxed), 0);
        assert_eq!(pool.paths[1].punch_rx.load(Ordering::Relaxed), 1);
        pool.paths[1].io.writable().await?;
        socket.try_send(&Transmit {
            destination: target,
            src_ip: None,
            contents: b"single",
            ecn: None,
            segment_size: None,
        })?;
        let (n, src) = peer.recv_from(&mut buf).await?;
        assert_eq!(src, alternate);
        assert_eq!(&buf[..n], b"single");
        assert_eq!(
            peer.try_recv_from(&mut buf).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );

        pool.replies.lock().unwrap().get_mut(&target).unwrap().0 = Instant::now() - PATH_IDLE;
        assert_eq!(pool.choose(target, None), Some(0));
        Ok(())
    })
    .await?
}
