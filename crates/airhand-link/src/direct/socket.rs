use std::collections::HashMap;
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use airhand_proto::probe::{REFLEX_LEN, REFLEX_MAGIC, ReflexPacket};
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, Runtime, UdpPoller};
use tokio::sync::{mpsc, oneshot};

use super::punch::{PUNCH_MAGIC, PunchPacket};

const PUNCH_EVENT_QUEUE: usize = 256;
const MAX_INFLIGHT_REFLEX: usize = 64;

#[derive(Debug, Clone)]
pub(crate) struct PunchEvent {
    pub from: SocketAddr,
    pub pkt: PunchPacket,
}

#[cfg(test)]
pub(crate) trait AuxSpawner: Send + Sync + std::fmt::Debug {
    fn bind_aux(&self) -> io::Result<(Arc<dyn AsyncUdpSocket>, SocketAddr)>;
    fn spray_range(&self) -> Option<std::ops::RangeInclusive<u16>> {
        None
    }
}

#[derive(Debug, Default)]
struct PunchMux {
    #[cfg(any(windows, test))]
    physical: Option<Arc<split::Split>>,
    tokens: HashMap<[u8; 16], mpsc::Sender<PunchEvent>>,
    reflex: HashMap<u64, oneshot::Sender<SocketAddr>>,
}

#[derive(Debug)]
struct PunchSocket {
    inner: Arc<dyn AsyncUdpSocket>,
    mux: Mutex<PunchMux>,
    uplink: Option<crate::bypass::PhysicalUplink>,
    #[cfg(feature = "test-hooks")]
    only_to: Mutex<Option<SocketAddr>>,
    #[cfg(test)]
    aux_spawner: Option<Arc<dyn AuxSpawner>>,
}

impl PunchSocket {
    fn handle_control_datagram(&self, pkt_bytes: &[u8], from: SocketAddr, _dst: Option<IpAddr>) -> bool {
        let len = pkt_bytes.len();
        if len >= PUNCH_MAGIC.len() && pkt_bytes[..PUNCH_MAGIC.len()] == PUNCH_MAGIC {
            if let Some(pkt) = PunchPacket::decode(pkt_bytes) {
                let tx = self.mux.lock().unwrap().tokens.get(&pkt.token).cloned();
                if let Some(tx) = tx {
                    #[cfg(any(windows, test))]
                    if let Some(src) = _dst && let Some(pool) = &self.mux.lock().unwrap().physical {
                        pool.remember(super::canonical(from), src.to_canonical());
                    }
                    let _ = tx.try_send(PunchEvent {
                        from: super::canonical(from),
                        pkt,
                    });
                }
            }
            return true;
        }
        if len == REFLEX_LEN && pkt_bytes[..REFLEX_MAGIC.len()] == REFLEX_MAGIC {
            if let Some((nonce, observed)) = ReflexPacket::decode_response(pkt_bytes) {
                let tx = self.mux.lock().unwrap().reflex.remove(&nonce);
                if let Some(tx) = tx {
                    let _ = tx.send(observed);
                }
            }
            return true;
        }
        false
    }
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
        match self.inner.try_send(transmit) {
            Ok(()) => Ok(()),
            #[cfg(windows)]
            Err(e) if transmit.src_ip.is_some() && e.raw_os_error() == Some(10022) => {
                let fallback = Transmit {
                    destination: transmit.destination,
                    ecn: transmit.ecn,
                    contents: transmit.contents,
                    segment_size: transmit.segment_size,
                    src_ip: None,
                };
                self.inner.try_send(&fallback)
            }
            Err(e) => Err(e),
        }
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        loop {
            let n = match self.inner.poll_recv(cx, bufs, meta) {
                Poll::Ready(Ok(n)) => n,
                other => return other,
            };
            let mut kept = 0usize;
            for i in 0..n {
                let len = meta[i].len.min(bufs[i].len());
                let from = meta[i].addr;
                let stride = meta[i].stride;
                let consumed = if stride == 0 || stride >= len {
                    self.handle_control_datagram(&bufs[i][..len], from, meta[i].dst_ip)
                } else {
                    let mut chunks = bufs[i][..len].chunks(stride);
                    if chunks.next().is_some_and(|first| {
                        (first.len() >= PUNCH_MAGIC.len()
                            && first[..PUNCH_MAGIC.len()] == PUNCH_MAGIC)
                            || (first.len() == REFLEX_LEN
                                && first[..REFLEX_MAGIC.len()] == REFLEX_MAGIC)
                    }) {
                        for seg in bufs[i][..len].chunks(stride) {
                            let _ = self.handle_control_datagram(seg, from, meta[i].dst_ip);
                        }
                        true
                    } else {
                        false
                    }
                };
                if consumed {
                    continue;
                }
                if kept != i {
                    if bufs[kept].len() < len {
                        continue;
                    }
                    let (left, right) = bufs.split_at_mut(i);
                    left[kept][..len].copy_from_slice(&right[0][..len]);
                    meta[i].len = len;
                    meta.swap(kept, i);
                } else {
                    meta[i].len = len;
                }
                kept += 1;
            }
            if kept > 0 {
                return Poll::Ready(Ok(kept));
            }
        }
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

pub(crate) struct PunchGuard {
    sock: Option<Arc<PunchSocket>>,
    token: [u8; 16],
}

impl Drop for PunchGuard {
    fn drop(&mut self) {
        if let Some(sock) = &self.sock {
            let mut mux = sock.mux.lock().unwrap();
            mux.tokens.remove(&self.token);
            #[cfg(any(windows, test))]
            if let Some(pool) = mux.physical.clone() {
                drop(mux);
                pool.log_punch_totals();
            }
        }
    }
}

struct ReflexGuard<'a> {
    sock: &'a PunchSocket,
    nonce: u64,
}

impl Drop for ReflexGuard<'_> {
    fn drop(&mut self) {
        self.sock.mux.lock().unwrap().reflex.remove(&self.nonce);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PhysicalRetry {
    Off,
    BindAgain,
    DetectTun,
}

impl PhysicalRetry {
    pub(crate) fn for_system(enabled: bool, tun_detected: bool, windows: bool) -> Self {
        match (enabled, tun_detected, windows) {
            (true, true, _) => Self::BindAgain,
            (true, false, true) => Self::DetectTun,
            _ => Self::Off,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Punch {
    socket: Option<Arc<PunchSocket>>,
    pub(crate) retry_physical: PhysicalRetry,
}

impl Punch {
    pub(crate) fn noop() -> Self {
        Self { socket: None, retry_physical: PhysicalRetry::Off }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.socket.is_some()
    }

    pub(crate) fn uplink(&self) -> Option<&crate::bypass::PhysicalUplink> {
        self.socket.as_ref().and_then(|s| s.uplink.as_ref())
    }

    pub(crate) fn local_addr(&self) -> io::Result<SocketAddr> {
        let sock = self
            .socket
            .as_ref()
            .ok_or_else(|| io::Error::other("punch socket inactive"))?;
        sock.local_addr()
    }

    pub(crate) fn sources(&self) -> Vec<IpAddr> {
        #[cfg(any(windows, test))]
        if let Some(sock) = &self.socket && let Some(pool) = &sock.mux.lock().unwrap().physical {
            return pool.sources();
        }
        Vec::new()
    }

    fn send_raw(&self, to: SocketAddr, contents: &[u8], _source: Option<IpAddr>) {
        let Some(sock) = &self.socket else {
            return;
        };
        #[cfg(any(windows, test))]
        let pool = sock.mux.lock().unwrap().physical.clone();
        #[cfg(any(windows, test))]
        if let Some(pool) = pool {
            pool.probe(to, contents, _source);
            return;
        }
        let to = match (to, sock.local_addr()) {
            (SocketAddr::V4(v4), Ok(SocketAddr::V6(_))) => {
                SocketAddr::new(v4.ip().to_ipv6_mapped().into(), v4.port())
            }
            (SocketAddr::V6(_), Ok(SocketAddr::V4(_))) => return,
            _ => to,
        };
        let _ = sock.try_send(&Transmit {
            destination: to,
            ecn: None,
            contents,
            segment_size: None,
            src_ip: None,
        });
    }

    pub(crate) fn send_punch(&self, to: SocketAddr, pkt: &PunchPacket) {
        let (buf, len) = pkt.encode();
        self.send_raw(to, &buf[..len], None);
    }

    pub(crate) fn register(&self, token: [u8; 16]) -> (mpsc::Receiver<PunchEvent>, PunchGuard) {
        let (tx, rx) = mpsc::channel(PUNCH_EVENT_QUEUE);
        if let Some(sock) = &self.socket {
            sock.mux.lock().unwrap().tokens.insert(token, tx);
        }
        (
            rx,
            PunchGuard {
                sock: self.socket.clone(),
                token,
            },
        )
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) async fn reflex_probe(&self, to: SocketAddr, wait: Duration) -> Option<SocketAddr> {
        self.reflex_probe_from(to, wait, None).await
    }

    pub(crate) async fn reflex_probe_from(
        &self, to: SocketAddr, wait: Duration, source: Option<IpAddr>,
    ) -> Option<SocketAddr> {
        let sock = self.socket.as_ref()?;
        let (tx, mut rx) = oneshot::channel();
        let nonce: u64 = {
            let mut mux = sock.mux.lock().unwrap();
            if mux.reflex.len() >= MAX_INFLIGHT_REFLEX {
                return None;
            }
            let mut n = rand::random::<u64>();
            while mux.reflex.contains_key(&n) {
                n = rand::random::<u64>();
            }
            mux.reflex.insert(n, tx);
            n
        };
        let _guard = ReflexGuard { sock, nonce };
        let req = ReflexPacket::encode_request(nonce);
        self.send_raw(to, &req, source);
        let half = (wait / 2).max(Duration::from_millis(20));
        match tokio::time::timeout(half, &mut rx).await {
            Ok(Ok(addr)) => Some(super::canonical(addr)),
            Ok(Err(_)) => None,
            Err(_) => {
                self.send_raw(to, &req, source);
                let rem = wait.saturating_sub(half);
                if rem.is_zero() {
                    return None;
                }
                tokio::time::timeout(rem, &mut rx)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .map(super::canonical)
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn aux_spawner(&self) -> Option<Arc<dyn AuxSpawner>> {
        self.socket.as_ref().and_then(|s| s.aux_spawner.clone())
    }

    #[cfg(feature = "test-hooks")]
    pub fn only_to(&self, addr: Option<SocketAddr>) {
        if let Some(sock) = &self.socket {
            *sock.only_to.lock().unwrap() = addr;
        }
    }
}

pub(crate) type Bound = (Arc<dyn AsyncUdpSocket>, Punch, Arc<dyn Runtime>);

pub(crate) fn wrap_std(
    std_sock: std::net::UdpSocket,
    runtime: &Arc<dyn Runtime>,
) -> io::Result<(Arc<dyn AsyncUdpSocket>, Punch)> {
    wrap_std_with_uplink(std_sock, runtime, None)
}

pub(crate) fn wrap_std_with_uplink(
    std_sock: std::net::UdpSocket,
    runtime: &Arc<dyn Runtime>,
    uplink: Option<crate::bypass::PhysicalUplink>,
) -> io::Result<(Arc<dyn AsyncUdpSocket>, Punch)> {
    wrap_inner(runtime.wrap_udp_socket(std_sock)?, uplink)
}

fn wrap_inner(inner: Arc<dyn AsyncUdpSocket>, uplink: Option<crate::bypass::PhysicalUplink>) -> io::Result<(Arc<dyn AsyncUdpSocket>, Punch)> {
    let wrapped = Arc::new(PunchSocket {
        inner,
        mux: Mutex::default(),
        uplink,
        #[cfg(feature = "test-hooks")]
        only_to: Default::default(),
        #[cfg(test)]
        aux_spawner: None,
    });
    Ok((wrapped.clone(), Punch { socket: Some(wrapped), retry_physical: PhysicalRetry::Off }))
}

pub(crate) fn wrap_plain(inner: Arc<dyn AsyncUdpSocket>) -> Arc<dyn AsyncUdpSocket> {
    Arc::new(PunchSocket {
        inner,
        mux: Mutex::default(),
        uplink: None,
        #[cfg(feature = "test-hooks")]
        only_to: Default::default(),
        #[cfg(test)]
        aux_spawner: None,
    })
}

#[cfg(test)]
pub(crate) fn wrap_async(
    inner: Arc<dyn AsyncUdpSocket>,
    aux_spawner: Option<Arc<dyn AuxSpawner>>,
) -> (Arc<dyn AsyncUdpSocket>, Punch) {
    let wrapped = Arc::new(PunchSocket {
        inner,
        mux: Mutex::default(),
        uplink: None,
        #[cfg(feature = "test-hooks")]
        only_to: Default::default(),
        aux_spawner,
    });
    (wrapped.clone(), Punch { socket: Some(wrapped), retry_physical: PhysicalRetry::Off })
}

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
    let (wrapped, punch) = wrap_std(socket, &runtime)?;
    Ok((wrapped, punch, runtime))
}

#[cfg(windows)]
pub(super) fn bind_v6_source(up: &crate::bypass::PhysicalUplink) -> io::Result<Bound> {
    let runtime = quinn::default_runtime().ok_or_else(|| io::Error::other("no async runtime"))?;
    let pool = split::bind_v6_source(up)?;
    let (wrapped, punch) = wrap_inner(pool.clone(), Some(up.clone()))?;
    if let Some(sock) = &punch.socket {
        sock.mux.lock().unwrap().physical = Some(pool);
    }
    Ok((wrapped, punch, runtime))
}

pub(crate) fn bind_bypass(
    peer: SocketAddr,
    uplink: &crate::bypass::PhysicalUplink,
) -> io::Result<Bound> {
    let runtime =
        quinn::default_runtime().ok_or_else(|| io::Error::other("no async runtime found"))?;
    #[cfg(windows)]
    let pool = split::bind(peer, uplink)?;
    #[cfg(windows)]
    let inner = pool.clone();
    #[cfg(not(windows))]
    let inner = runtime.wrap_udp_socket(crate::udp::bind_on_uplink(peer, uplink)?)?;
    let (wrapped, punch) = wrap_inner(inner, Some(uplink.clone()))?;
    #[cfg(windows)]
    if let Some(socket) = &punch.socket {
        socket.mux.lock().unwrap().physical = Some(pool);
    }
    Ok((wrapped, punch, runtime))
}

#[cfg(any(windows, test))]
mod split;


#[test]
fn rediscovery_requires_smart_routing_and_respects_opt_out() {
    use PhysicalRetry::*;
    assert_eq!(PhysicalRetry::for_system(false, true, true), Off);
    assert_eq!(PhysicalRetry::for_system(false, false, true), Off);
    assert_eq!(PhysicalRetry::for_system(true, false, false), Off);
    assert_eq!(PhysicalRetry::for_system(true, false, true), DetectTun);
    assert_eq!(PhysicalRetry::for_system(true, true, true), BindAgain);
}
