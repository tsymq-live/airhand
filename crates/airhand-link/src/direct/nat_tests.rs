use std::collections::{HashMap, HashSet};
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::ops::RangeInclusive;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use airhand_proto::probe::ReflexPacket;
use airhand_proto::session::{DirectOffer, HostMsg};
use airhand_proto::{framing, session::MAX_DIRECT_ADDRS};
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, Endpoint, EndpointConfig, UdpPoller};
use tokio::sync::{Notify, mpsc};

use super::host::{DirectHub, HostLink};
use super::portmap::PortMapper;
use super::punch::PUNCH_MAGIC;
use super::socket::{self, AuxSpawner};
use crate::debug::{ControllerDirectState, HostDirectState};
use crate::lanes::{Inbox, Via};
use crate::net::DirectTransport;
use crate::paths::{DatagramSender, PathKind, Paths};
use crate::secure::test_lane;
use crate::tasks::OwnedTask;
use crate::tests::quic_pair;

const HOST_PRIV_IP: Ipv4Addr = Ipv4Addr::new(10, 10, 0, 2);
const HOST_PUB_IP: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 10);
const CTRL_PRIV_IP: Ipv4Addr = Ipv4Addr::new(10, 20, 0, 2);
const CTRL_PUB_IP: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 20);
const BIRTHDAY_RANGE: RangeInclusive<u16> = 40000..=40600;

fn reflectors() -> Vec<SocketAddr> {
    vec![
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 443),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2)), 443),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 3)), 443),
    ]
}

#[derive(Debug, Clone)]
enum SimNatMode {
    #[allow(dead_code)]
    Open,
    FullCone,
    AddressRestrictedCone,
    PortRestrictedCone,
    SymmetricSeq(i32),
    SymmetricRand(RangeInclusive<u16>),
}

#[derive(Debug)]
struct NatBox {
    mode: SimNatMode,
    public_ip: Ipv4Addr,
    private_ip: Ipv4Addr,
    next_internal_port: u16,
    next_cone_ext_port: u16,
    next_seq_port: u16,
    // internal_port -> sender to deliver packets to the socket
    deliver: HashMap<u16, mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>>,
    // Cone modes: internal_port -> external_port
    cone_map: HashMap<u16, u16>,
    // Symmetric modes: (internal_port, external_dst) -> external_port
    sym_map: HashMap<(u16, SocketAddr), u16>,
    // external_port -> internal_port
    ext_to_int: HashMap<u16, u16>,
    // external_port -> permitted remote IPs (AddressRestricted)
    allowed_ips: HashMap<u16, HashSet<IpAddr>>,
    // external_port -> permitted remote SocketAddrs (PortRestricted / Symmetric)
    allowed_tuples: HashMap<u16, HashSet<SocketAddr>>,
}

impl NatBox {
    fn new(mode: SimNatMode, public_ip: Ipv4Addr, private_ip: Ipv4Addr) -> Self {
        Self {
            mode,
            public_ip,
            private_ip,
            next_internal_port: 45000,
            next_cone_ext_port: 52000,
            next_seq_port: 31000,
            deliver: HashMap::new(),
            cone_map: HashMap::new(),
            sym_map: HashMap::new(),
            ext_to_int: HashMap::new(),
            allowed_ips: HashMap::new(),
            allowed_tuples: HashMap::new(),
        }
    }

    fn alloc_socket(&mut self) -> (u16, mpsc::UnboundedReceiver<(SocketAddr, Vec<u8>)>) {
        let int_port = self.next_internal_port;
        self.next_internal_port = self.next_internal_port.wrapping_add(1).max(1024);
        let (tx, rx) = mpsc::unbounded_channel();
        self.deliver.insert(int_port, tx);
        (int_port, rx)
    }

    fn outbound(&mut self, int_port: u16, dst: SocketAddr) -> SocketAddr {
        let dst = super::canonical(dst);
        let ext_port = match &self.mode {
            SimNatMode::Open => {
                self.ext_to_int.insert(int_port, int_port);
                return SocketAddr::new(IpAddr::V4(self.public_ip), int_port);
            }
            SimNatMode::FullCone
            | SimNatMode::AddressRestrictedCone
            | SimNatMode::PortRestrictedCone => {
                if let Some(&p) = self.cone_map.get(&int_port) {
                    p
                } else {
                    let mut p = self.next_cone_ext_port;
                    while self.ext_to_int.contains_key(&p) {
                        p = p.wrapping_add(1).max(1024);
                    }
                    self.next_cone_ext_port = p.wrapping_add(1).max(1024);
                    self.cone_map.insert(int_port, p);
                    self.ext_to_int.insert(p, int_port);
                    p
                }
            }
            SimNatMode::SymmetricSeq(delta) => {
                if let Some(&p) = self.sym_map.get(&(int_port, dst)) {
                    p
                } else {
                    let mut p = self.next_seq_port;
                    while self.ext_to_int.contains_key(&p) {
                        p = p.wrapping_add_signed(*delta as i16);
                        if p < 1024 {
                            p = 31000;
                        }
                    }
                    self.next_seq_port = p.wrapping_add_signed(*delta as i16);
                    if self.next_seq_port < 1024 {
                        self.next_seq_port = 31000;
                    }
                    self.sym_map.insert((int_port, dst), p);
                    self.ext_to_int.insert(p, int_port);
                    p
                }
            }
            SimNatMode::SymmetricRand(range) => {
                if let Some(&p) = self.sym_map.get(&(int_port, dst)) {
                    p
                } else {
                    let (lo, hi) = if int_port == 45000 {
                        (20000, 29999)
                    } else {
                        (*range.start(), *range.end())
                    };
                    let mut p = rand::random_range(lo..=hi);
                    for _ in 0..128 {
                        if !self.ext_to_int.contains_key(&p) {
                            break;
                        }
                        p = rand::random_range(lo..=hi);
                    }
                    self.sym_map.insert((int_port, dst), p);
                    self.ext_to_int.insert(p, int_port);
                    p
                }
            }
        };

        self.allowed_ips.entry(ext_port).or_default().insert(dst.ip());
        self.allowed_tuples.entry(ext_port).or_default().insert(dst);
        SocketAddr::new(IpAddr::V4(self.public_ip), ext_port)
    }

    fn resolve_inbound(
        &self,
        src: SocketAddr,
        ext_port: u16,
    ) -> Option<(u16, mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>)> {
        let &int_port = self.ext_to_int.get(&ext_port)?;
        let allowed = match self.mode {
            SimNatMode::Open | SimNatMode::FullCone => true,
            SimNatMode::AddressRestrictedCone => self
                .allowed_ips
                .get(&ext_port)
                .is_some_and(|ips| ips.contains(&src.ip())),
            SimNatMode::PortRestrictedCone
            | SimNatMode::SymmetricSeq(_)
            | SimNatMode::SymmetricRand(_) => self
                .allowed_tuples
                .get(&ext_port)
                .is_some_and(|tuples| tuples.contains(&src)),
        };
        if !allowed {
            return None;
        }
        self.deliver
            .get(&int_port)
            .cloned()
            .map(|tx| (int_port, tx))
    }

    fn inbound(&self, src: SocketAddr, ext_port: u16, payload: &[u8]) {
        if let Some((_, tx)) = self.resolve_inbound(src, ext_port) {
            let _ = tx.send((src, payload.to_vec()));
        }
    }

    fn bind_addr(&self, int_port: u16) -> SocketAddr {
        let ip = match self.mode {
            SimNatMode::Open => self.public_ip,
            _ => self.private_ip,
        };
        SocketAddr::new(IpAddr::V4(ip), int_port)
    }
}

fn is_control_punch(payload: &[u8]) -> bool {
    payload.len() >= PUNCH_MAGIC.len() && payload[..4] == PUNCH_MAGIC
}

#[derive(Debug)]
struct SimNetwork {
    host: NatBox,
    ctrl: NatBox,
    reflectors: HashSet<SocketAddr>,
    delays: HashMap<(bool, u16), Duration>,
    blocked: HashMap<(bool, u16), Arc<AtomicBool>>,
    drop_host_to_ctrl_punches: bool,
}

type PendingDelivery = (
    mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>,
    SocketAddr,
    Vec<u8>,
    Duration,
);

impl SimNetwork {
    fn new(host_mode: SimNatMode, ctrl_mode: SimNatMode) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            host: NatBox::new(host_mode, HOST_PUB_IP, HOST_PRIV_IP),
            ctrl: NatBox::new(ctrl_mode, CTRL_PUB_IP, CTRL_PRIV_IP),
            reflectors: reflectors().into_iter().collect(),
            delays: HashMap::new(),
            blocked: HashMap::new(),
            drop_host_to_ctrl_punches: false,
        }))
    }

    fn is_port_blocked(&self, is_host: bool, int_port: u16) -> bool {
        self.blocked
            .get(&(is_host, int_port))
            .is_some_and(|b| b.load(Ordering::Relaxed))
    }

    fn send(
        &mut self,
        from_host: bool,
        int_port: u16,
        dst: SocketAddr,
        payload: &[u8],
    ) -> Option<PendingDelivery> {
        let dst = super::canonical(dst);
        let mapped_src = if from_host {
            self.host.outbound(int_port, dst)
        } else {
            self.ctrl.outbound(int_port, dst)
        };

        if self.reflectors.contains(&dst) {
            if let Some(nonce) = ReflexPacket::decode_request(payload) {
                let resp = ReflexPacket::encode_response(nonce, mapped_src);
                if from_host {
                    self.host.inbound(dst, mapped_src.port(), &resp);
                } else {
                    self.ctrl.inbound(dst, mapped_src.port(), &resp);
                }
            }
            return None;
        }

        if from_host {
            if dst.ip() != IpAddr::V4(CTRL_PUB_IP) {
                return None;
            }
            if self.drop_host_to_ctrl_punches && is_control_punch(payload) {
                return None;
            }
            if self.is_port_blocked(true, int_port) {
                return None;
            }
            let (dst_port, tx) = self.ctrl.resolve_inbound(mapped_src, dst.port())?;
            if self.is_port_blocked(false, dst_port) {
                return None;
            }
            let delay = self
                .delays
                .get(&(true, int_port))
                .copied()
                .unwrap_or(Duration::ZERO)
                .max(
                    self.delays
                        .get(&(false, dst_port))
                        .copied()
                        .unwrap_or(Duration::ZERO),
                );
            Some((tx, mapped_src, payload.to_vec(), delay))
        } else {
            if dst.ip() != IpAddr::V4(HOST_PUB_IP) {
                return None;
            }
            if self.is_port_blocked(false, int_port) {
                return None;
            }
            let (dst_port, tx) = self.host.resolve_inbound(mapped_src, dst.port())?;
            if self.is_port_blocked(true, dst_port) {
                return None;
            }
            let delay = self
                .delays
                .get(&(false, int_port))
                .copied()
                .unwrap_or(Duration::ZERO)
                .max(
                    self.delays
                        .get(&(true, dst_port))
                        .copied()
                        .unwrap_or(Duration::ZERO),
                );
            Some((tx, mapped_src, payload.to_vec(), delay))
        }
    }
}

#[derive(Debug)]
struct SimPoller;

impl UdpPoller for SimPoller {
    fn poll_writable(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

struct SimUdpSocket {
    net: Arc<Mutex<SimNetwork>>,
    is_host: bool,
    int_port: u16,
    local: SocketAddr,
    rx: Mutex<mpsc::UnboundedReceiver<(SocketAddr, Vec<u8>)>>,
}

impl std::fmt::Debug for SimUdpSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimUdpSocket")
            .field("is_host", &self.is_host)
            .field("local", &self.local)
            .finish()
    }
}

impl SimUdpSocket {
    fn bind(net: Arc<Mutex<SimNetwork>>, is_host: bool) -> Arc<Self> {
        let (int_port, local, rx) = {
            let mut n = net.lock().unwrap();
            let box_ref = if is_host { &mut n.host } else { &mut n.ctrl };
            let (port, rx) = box_ref.alloc_socket();
            let local = box_ref.bind_addr(port);
            (port, local, rx)
        };
        Arc::new(Self {
            net,
            is_host,
            int_port,
            local,
            rx: Mutex::new(rx),
        })
    }
}

impl AsyncUdpSocket for SimUdpSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(SimPoller)
    }

    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        let delivery = self.net.lock().unwrap().send(
            self.is_host,
            self.int_port,
            transmit.destination,
            transmit.contents,
        );
        if let Some((tx, from, data, delay)) = delivery {
            if delay.is_zero() {
                let _ = tx.send((from, data));
            } else {
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = tx.send((from, data));
                });
            }
        }
        Ok(())
    }

    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        if bufs.is_empty() || meta.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let mut rx = self.rx.lock().unwrap();
        match rx.poll_recv(cx) {
            Poll::Ready(Some((from, data))) => {
                let n = data.len().min(bufs[0].len());
                bufs[0][..n].copy_from_slice(&data[..n]);
                meta[0] = RecvMeta {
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

#[derive(Debug)]
struct SimAuxSpawner {
    net: Arc<Mutex<SimNetwork>>,
    is_host: bool,
    range: Option<RangeInclusive<u16>>,
}

impl AuxSpawner for SimAuxSpawner {
    fn bind_aux(&self) -> io::Result<(Arc<dyn AsyncUdpSocket>, SocketAddr)> {
        let sock = SimUdpSocket::bind(Arc::clone(&self.net), self.is_host);
        let local = sock.local;
        Ok((sock, local))
    }

    fn spray_range(&self) -> Option<RangeInclusive<u16>> {
        self.range.clone()
    }
}

async fn run_nat_scenario(
    host_mode: SimNatMode,
    ctrl_mode: SimNatMode,
    birthday_range: Option<RangeInclusive<u16>>,
) -> (HostDirectState, ControllerDirectState, bool, bool) {
    let runtime = quinn::default_runtime().expect("tokio runtime");
    let net = SimNetwork::new(host_mode, ctrl_mode);

    let host_raw = SimUdpSocket::bind(Arc::clone(&net), true);
    let host_spawner = Arc::new(SimAuxSpawner {
        net: Arc::clone(&net),
        is_host: true,
        range: birthday_range.clone(),
    });
    let (host_wrapped, host_punch) = socket::wrap_async(host_raw, Some(host_spawner));
    let host_ep = Endpoint::new_with_abstract_socket(
        EndpointConfig::default(),
        None,
        host_wrapped,
        runtime.clone(),
    )
    .unwrap();

    let ctrl_raw = SimUdpSocket::bind(Arc::clone(&net), false);
    let ctrl_spawner = Arc::new(SimAuxSpawner {
        net: Arc::clone(&net),
        is_host: false,
        range: birthday_range,
    });
    let (ctrl_wrapped, ctrl_punch) = socket::wrap_async(ctrl_raw, Some(ctrl_spawner));
    let ctrl_ep = Endpoint::new_with_abstract_socket(
        EndpointConfig::default(),
        None,
        ctrl_wrapped,
        runtime,
    )
    .unwrap();

    let (host_relay, ctrl_relay) = quic_pair().await;
    let (hub, _hub_task) = DirectHub::start(&host_ep, &host_punch, &host_relay).unwrap();
    hub.update_reflectors(reflectors());

    let host_paths = Paths::new(host_relay);
    let (host_sealer, _host_opener) = test_lane(false);
    let host_datagrams = DatagramSender::new(1, host_paths.clone(), host_sealer);
    let (echo_tx, echoes) = mpsc::channel(8);
    let host_inbox = Inbox::new();
    let (out, mut ctrl_rx, _bulk_rx) = crate::host::queue::channel();
    let (answers_tx, answers_rx) = mpsc::channel(8);
    let (kf_tx, _) = mpsc::channel(4);
    let started = Arc::new(Notify::new());
    let host_debug = Arc::new(Mutex::new(HostDirectState::default()));

    let host_initial_obs = net
        .lock()
        .unwrap()
        .host
        .outbound(45000, reflectors()[0]);

    let host_task = OwnedTask(tokio::spawn(super::host::run(super::host::Session {
        prefer_direct: false,
        link: HostLink {
            hub: hub.clone(),
            observed: host_initial_obs,
        },
        peer_key: [0x11; 32],
        session_id: 1,
        paths: host_paths.clone(),
        datagrams: host_datagrams,
        echoes,
        feed: host_inbox.feed.clone(),
        out,
        answers: answers_rx,
        acks: Arc::new(OnceLock::new()),
        keyframe: kf_tx.downgrade(),
        started: started.clone(),
        debug: host_debug.clone(),
    })));

    let ctrl_paths = Paths::new(ctrl_relay);
    let ctrl_inbox = Inbox::new();
    let (offers_tx, offers_rx) = mpsc::channel(8);
    let ctrl_debug = Arc::new(Mutex::new(ControllerDirectState::default()));

    let ctrl_initial_obs = net
        .lock()
        .unwrap()
        .ctrl
        .outbound(45000, reflectors()[0]);

    let ans_tx_clone = answers_tx.clone();
    let ctrl_task = OwnedTask(tokio::spawn(super::controller::run(
        super::controller::Session {
            endpoint: ctrl_ep,
            punch: ctrl_punch,
            primary_kind: PathKind::System,
            alt: None,
            hub: None,
            reflectors: Arc::new(Mutex::new(reflectors())),
            bypass_reflectors: Arc::default(),
            portmap: PortMapper::disabled(),
            peer_key: [0x22; 32],
            direct_hints: Arc::new(super::MemoryDirectPathStore::default()),
            session_id: 1,
            observed: ctrl_initial_obs,
            paths: ctrl_paths.clone(),
            feed: ctrl_inbox.feed.clone(),
            offers: offers_rx,
            answer: Box::new(move |offer: DirectOffer| {
                let _ = ans_tx_clone.try_send(offer);
            }),
            debug: ctrl_debug.clone(),
        },
    )));

    let bridge_task = OwnedTask(tokio::spawn(async move {
        while let Some(bytes) = ctrl_rx.recv().await {
            if let Ok(HostMsg::Direct(offer)) = framing::decode_known(&bytes[framing::PREFIX..]) {
                let _ = offers_tx.send(offer).await;
            }
        }
    }));

    started.notify_one();

    let established = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if host_paths.direct().is_some() && ctrl_paths.direct().is_some() {
                let h = host_debug.lock().unwrap().clone();
                let c = ctrl_debug.lock().unwrap().clone();
                if h.direct_peer_addr.is_some() && c.direct_peer_addr.is_some() {
                    break (h, c);
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;

    let (h_state, c_state) = match established {
        Ok(pair) => pair,
        Err(_) => {
            let h = host_debug.lock().unwrap().clone();
            let c = ctrl_debug.lock().unwrap().clone();
            panic!(
                "timed out waiting for direct path! host_state={h:?}, ctrl_state={c:?}, MAX_DIRECT_ADDRS={MAX_DIRECT_ADDRS}"
            );
        }
    };

    let host_has_direct = host_paths.direct().is_some();
    let ctrl_has_direct = ctrl_paths.direct().is_some();

    drop(echo_tx);
    drop(kf_tx);
    drop(_bulk_rx);
    drop(host_inbox);
    drop(ctrl_inbox);
    drop(bridge_task);
    drop(ctrl_task);
    drop(host_task);

    (h_state, c_state, host_has_direct, ctrl_has_direct)
}

#[tokio::test]
async fn cone_to_cone_direct_succeeds() {
    let (h, c, hd, cd) = run_nat_scenario(
        SimNatMode::PortRestrictedCone,
        SimNatMode::PortRestrictedCone,
        None,
    )
    .await;
    assert!(hd && cd);
    assert_eq!(h.nat_type.as_deref(), Some("cone"));
    assert_eq!(c.nat_type.as_deref(), Some("cone"));
    assert_eq!(h.round, 1);
}

#[tokio::test]
async fn symmetric_host_to_full_cone_controller_via_prflx() {
    let (h, c, hd, cd) = run_nat_scenario(
        SimNatMode::SymmetricRand(BIRTHDAY_RANGE),
        SimNatMode::FullCone,
        None,
    )
    .await;
    assert!(hd && cd);
    assert_eq!(h.nat_type.as_deref(), Some("symmetric_rand"));
    assert_eq!(c.nat_type.as_deref(), Some("cone"));
    assert_eq!(h.round, 1);
    assert!(c.prflx_discovered >= 1);
}

#[tokio::test]
async fn address_restricted_host_to_symmetric_controller_via_prflx() {
    let (h, c, hd, cd) = run_nat_scenario(
        SimNatMode::AddressRestrictedCone,
        SimNatMode::SymmetricRand(BIRTHDAY_RANGE),
        None,
    )
    .await;
    assert!(hd && cd);
    assert_eq!(h.nat_type.as_deref(), Some("cone"));
    assert_eq!(c.nat_type.as_deref(), Some("symmetric_rand"));
    assert_eq!(h.round, 1);
    assert!(h.prflx_discovered >= 1);
}

#[tokio::test]
async fn symmetric_seq_host_to_port_restricted_cone_controller() {
    let (h, c, hd, cd) = run_nat_scenario(
        SimNatMode::SymmetricSeq(2),
        SimNatMode::PortRestrictedCone,
        None,
    )
    .await;
    assert!(hd && cd);
    assert_eq!(h.nat_type.as_deref(), Some("symmetric_seq"));
    assert_eq!(c.nat_type.as_deref(), Some("cone"));
    assert_eq!(h.round, 1);
}

#[tokio::test]
async fn port_restricted_cone_host_to_symmetric_seq_controller() {
    let (h, c, hd, cd) = run_nat_scenario(
        SimNatMode::PortRestrictedCone,
        SimNatMode::SymmetricSeq(2),
        None,
    )
    .await;
    assert!(hd && cd);
    assert_eq!(h.nat_type.as_deref(), Some("cone"));
    assert_eq!(c.nat_type.as_deref(), Some("symmetric_seq"));
    assert_eq!(h.round, 1);
}

#[tokio::test]
async fn cone_host_to_symmetric_rand_controller_via_birthday() {
    let (h, c, hd, cd) = run_nat_scenario(
        SimNatMode::PortRestrictedCone,
        SimNatMode::SymmetricRand(BIRTHDAY_RANGE),
        Some(BIRTHDAY_RANGE),
    )
    .await;
    assert!(hd && cd);
    assert_eq!(h.nat_type.as_deref(), Some("cone"));
    assert_eq!(c.nat_type.as_deref(), Some("symmetric_rand"));
    assert!(h.round >= 2);
    assert_eq!(c.direct_method.as_deref(), Some("birthday_ctrl"));
}

#[tokio::test]
async fn symmetric_rand_host_to_cone_controller_via_birthday() {
    let (h, c, hd, cd) = run_nat_scenario(
        SimNatMode::SymmetricRand(BIRTHDAY_RANGE),
        SimNatMode::PortRestrictedCone,
        Some(BIRTHDAY_RANGE),
    )
    .await;
    assert!(hd && cd);
    assert_eq!(h.nat_type.as_deref(), Some("symmetric_rand"));
    assert_eq!(c.nat_type.as_deref(), Some("cone"));
    assert!(h.round >= 2);
    assert_eq!(h.direct_method.as_deref(), Some("birthday_host"));
}

#[tokio::test]
async fn dual_direct_hot_standby_and_failover() {
    let runtime = quinn::default_runtime().expect("tokio runtime");
    let net = SimNetwork::new(SimNatMode::PortRestrictedCone, SimNatMode::PortRestrictedCone);

    let mk_ep = |is_host: bool| {
        let raw = SimUdpSocket::bind(Arc::clone(&net), is_host);
        let (wrapped, punch) = socket::wrap_async(raw, None);
        let ep = Endpoint::new_with_abstract_socket(
            EndpointConfig::default(),
            None,
            wrapped,
            runtime.clone(),
        )
        .unwrap();
        (ep, punch)
    };

    let (host_sys_ep, host_sys_punch) = mk_ep(true);
    let (host_alt_ep, host_alt_punch) = mk_ep(true);
    let (ctrl_sys_ep, ctrl_sys_punch) = mk_ep(false);
    let (ctrl_alt_ep, ctrl_alt_punch) = mk_ep(false);

    let (host_relay, ctrl_relay) = quic_pair().await;
    let host_alt_tr = DirectTransport {
        endpoint: host_alt_ep,
        punch: host_alt_punch,
        kind: PathKind::PhysicalBypass,
    };
    let (hub, _hub_task) = DirectHub::start_with_alt(
        &host_sys_ep,
        &host_sys_punch,
        &host_relay,
        PathKind::System,
        Some(host_alt_tr),
        reflectors(),
    )
    .unwrap();
    hub.update_reflectors(reflectors());

    let host_paths = Paths::new(host_relay);
    let (host_sealer, mut host_opener) = test_lane(false);
    let host_datagrams = DatagramSender::new(1, host_paths.clone(), host_sealer);
    let (echo_tx, echoes) = mpsc::channel(32);
    let host_inbox = Inbox::new();
    let (out, mut ctrl_rx, _bulk_rx) = crate::host::queue::channel();
    let (answers_tx, answers_rx) = mpsc::channel(8);
    let (kf_tx, _) = mpsc::channel(4);
    let started = Arc::new(Notify::new());
    let host_debug = Arc::new(Mutex::new(HostDirectState::default()));

    let host_initial_obs = net
        .lock()
        .unwrap()
        .host
        .outbound(45000, reflectors()[0]);

    let host_task = OwnedTask(tokio::spawn(super::host::run(super::host::Session {
        prefer_direct: false,
        link: HostLink {
            hub: hub.clone(),
            observed: host_initial_obs,
        },
        peer_key: [0x11; 32],
        session_id: 1,
        paths: host_paths.clone(),
        datagrams: host_datagrams,
        echoes,
        feed: host_inbox.feed.clone(),
        out,
        answers: answers_rx,
        acks: Arc::new(OnceLock::new()),
        keyframe: kf_tx.downgrade(),
        started: started.clone(),
        debug: host_debug.clone(),
    })));

    let ctrl_paths = Paths::new(ctrl_relay);
    let ctrl_inbox = Inbox::new();
    let (offers_tx, offers_rx) = mpsc::channel(8);
    let ctrl_debug = Arc::new(Mutex::new(ControllerDirectState::default()));

    let ctrl_initial_obs = net
        .lock()
        .unwrap()
        .ctrl
        .outbound(45000, reflectors()[0]);

    let ans_tx_clone = answers_tx.clone();
    let ctrl_task = OwnedTask(tokio::spawn(super::controller::run(
        super::controller::Session {
            endpoint: ctrl_sys_ep,
            punch: ctrl_sys_punch,
            primary_kind: PathKind::System,
            alt: Some(DirectTransport {
                endpoint: ctrl_alt_ep,
                punch: ctrl_alt_punch,
                kind: PathKind::PhysicalBypass,
            }),
            hub: None,
            reflectors: Arc::new(Mutex::new(reflectors())),
            bypass_reflectors: Arc::new(Mutex::new(reflectors())),
            portmap: PortMapper::disabled(),
            peer_key: [0x22; 32],
            direct_hints: Arc::new(super::MemoryDirectPathStore::default()),
            session_id: 1,
            observed: ctrl_initial_obs,
            paths: ctrl_paths.clone(),
            feed: ctrl_inbox.feed.clone(),
            offers: offers_rx,
            answer: Box::new(move |offer: DirectOffer| {
                let _ = ans_tx_clone.try_send(offer);
            }),
            debug: ctrl_debug.clone(),
        },
    )));

    let bridge_task = OwnedTask(tokio::spawn(async move {
        while let Some(bytes) = ctrl_rx.recv().await {
            if let Ok(HostMsg::Direct(offer)) = framing::decode_known(&bytes[framing::PREFIX..]) {
                let _ = offers_tx.send(offer).await;
            }
        }
    }));

    let host_paths_echo = host_paths.clone();
    let mut ctrl_dgrams = ctrl_inbox.datagrams;
    let echo_task = OwnedTask(tokio::spawn(async move {
        while let Some((via, raw)) = ctrl_dgrams.recv().await {
            if let Some(airhand_proto::session::HostDatagram::Probe { t }) =
                crate::transport::open_datagram(&mut host_opener, &raw)
            {
                let delay = match via {
                    Via::Relay => Duration::from_millis(120),
                    Via::Direct | Via::DirectAlt => match host_paths_echo.direct_slot_kind(via) {
                        Some(PathKind::PhysicalBypass) => Duration::from_millis(5),
                        _ => Duration::from_millis(60),
                    },
                };
                let tx = echo_tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = tx.send((via, t)).await;
                });
            }
        }
    }));

    started.notify_one();

    // 1. Both primary and secondary (hot-standby) direct slots must attach on both peers.
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if host_paths.direct().is_some()
                && host_paths.alt_direct().is_some()
                && ctrl_paths.direct().is_some()
                && ctrl_paths.alt_direct().is_some()
                // A provisional connection may overlap its replacement for 80 ms.
                // Wait for the final disjoint pair before injecting a transport failure.
                && host_paths.direct_slot_kind(Via::Direct) != host_paths.direct_slot_kind(Via::DirectAlt)
                && ctrl_paths.direct_slot_kind(Via::Direct) != ctrl_paths.direct_slot_kind(Via::DirectAlt)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "timed out waiting for dual direct hot-standby slots: \
             host_direct={:?}, host_alt={:?}, ctrl_direct={:?}, ctrl_alt={:?}, \
             host_dbg={:?}, ctrl_dbg={:?}",
            host_paths.direct().map(|c| c.remote_address()),
            host_paths.alt_direct().map(|(c, k)| (c.remote_address(), k)),
            ctrl_paths.direct().map(|c| c.remote_address()),
            ctrl_paths.alt_direct().map(|(c, k)| (c.remote_address(), k)),
            *host_debug.lock().unwrap(),
            *ctrl_debug.lock().unwrap(),
        );
    });

    assert_ne!(
        host_paths.direct_slot_kind(Via::Direct),
        host_paths.direct_slot_kind(Via::DirectAlt)
    );
    assert_ne!(
        ctrl_paths.direct_slot_kind(Via::Direct),
        ctrl_paths.direct_slot_kind(Via::DirectAlt)
    );

    // 2. Host selector must promote/keep the lower-latency PhysicalBypass direct slot for media.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if host_paths.media_is_direct()
                && host_paths.active_direct_kind() == Some(PathKind::PhysicalBypass)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("timed out waiting for host selector to activate PhysicalBypass direct path");

    // 3. Simulate PhysicalBypass path failure; host must fail over immediately to System standby.
    let active_bypass = host_paths.direct().expect("active bypass conn");
    active_bypass.close(0u32.into(), b"simulate_drop");

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if host_paths.media_is_direct()
                && host_paths.active_direct_kind() == Some(PathKind::System)
                && host_paths.alt_direct().is_none()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for immediate failover to surviving System direct slot");

    let ctrl_surviving = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if ctrl_paths.direct().is_some() && ctrl_paths.alt_direct().is_none() {
                break true;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for controller to keep surviving direct slot");
    assert!(ctrl_surviving);
    assert!(host_paths.media_is_direct());

    drop(echo_task);
    drop(ctrl_inbox.audio);
    drop(ctrl_inbox.bulk);
    drop(ctrl_inbox.files);
    drop(ctrl_inbox.control);
    drop(ctrl_inbox.video);
    drop(kf_tx);
    drop(host_inbox);
    drop(bridge_task);
    drop(ctrl_task);
    drop(host_task);
}

#[tokio::test]
async fn unidirectional_host_to_controller_reverse_direct_succeeds() {
    let runtime = quinn::default_runtime().expect("tokio runtime");
    let net = SimNetwork::new(
        SimNatMode::SymmetricRand(BIRTHDAY_RANGE),
        SimNatMode::FullCone,
    );
    net.lock().unwrap().drop_host_to_ctrl_punches = true;

    let host_raw = SimUdpSocket::bind(Arc::clone(&net), true);
    let (host_wrapped, host_punch) = socket::wrap_async(host_raw, None);
    let host_ep = Endpoint::new_with_abstract_socket(
        EndpointConfig::default(),
        None,
        host_wrapped,
        runtime.clone(),
    )
    .unwrap();

    let ctrl_raw = SimUdpSocket::bind(Arc::clone(&net), false);
    let (ctrl_wrapped, ctrl_punch) = socket::wrap_async(ctrl_raw, None);
    let ctrl_ep = Endpoint::new_with_abstract_socket(
        EndpointConfig::default(),
        None,
        ctrl_wrapped,
        runtime,
    )
    .unwrap();

    let (host_relay, ctrl_relay) = quic_pair().await;
    let (hub, _hub_task) = DirectHub::start(&host_ep, &host_punch, &host_relay).unwrap();
    hub.update_reflectors(reflectors());

    let host_paths = Paths::new(host_relay);
    let (host_sealer, _host_opener) = test_lane(false);
    let host_datagrams = DatagramSender::new(1, host_paths.clone(), host_sealer);
    let (_echo_tx, echoes) = mpsc::channel(8);
    let host_inbox = Inbox::new();
    let (out, mut ctrl_rx, _bulk_rx) = crate::host::queue::channel();
    let (answers_tx, answers_rx) = mpsc::channel(8);
    let (kf_tx, _) = mpsc::channel(4);
    let started = Arc::new(Notify::new());
    let host_debug = Arc::new(Mutex::new(HostDirectState::default()));
    let host_initial_obs = net
        .lock()
        .unwrap()
        .host
        .outbound(45000, reflectors()[0]);

    let host_task = OwnedTask(tokio::spawn(super::host::run(super::host::Session {
        prefer_direct: false,
        link: HostLink {
            hub: hub.clone(),
            observed: host_initial_obs,
        },
        peer_key: [0x11; 32],
        session_id: 1,
        paths: host_paths.clone(),
        datagrams: host_datagrams,
        echoes,
        feed: host_inbox.feed.clone(),
        out,
        answers: answers_rx,
        acks: Arc::new(OnceLock::new()),
        keyframe: kf_tx.downgrade(),
        started: started.clone(),
        debug: host_debug.clone(),
    })));

    let ctrl_paths = Paths::new(ctrl_relay);
    let ctrl_inbox = Inbox::new();
    let (offers_tx, offers_rx) = mpsc::channel(8);
    let ctrl_debug = Arc::new(Mutex::new(ControllerDirectState::default()));
    let ctrl_initial_obs = net
        .lock()
        .unwrap()
        .ctrl
        .outbound(45000, reflectors()[0]);

    let ans_tx_clone = answers_tx.clone();
    let ctrl_task = OwnedTask(tokio::spawn(super::controller::run(
        super::controller::Session {
            endpoint: ctrl_ep,
            punch: ctrl_punch,
            primary_kind: PathKind::System,
            alt: None,
            hub: None,
            reflectors: Arc::new(Mutex::new(reflectors())),
            bypass_reflectors: Arc::default(),
            portmap: PortMapper::disabled(),
            peer_key: [0x22; 32],
            direct_hints: Arc::new(super::MemoryDirectPathStore::default()),
            session_id: 1,
            observed: ctrl_initial_obs,
            paths: ctrl_paths.clone(),
            feed: ctrl_inbox.feed.clone(),
            offers: offers_rx,
            answer: Box::new(move |offer: DirectOffer| {
                let _ = ans_tx_clone.try_send(offer);
            }),
            debug: ctrl_debug.clone(),
        },
    )));

    let bridge_task = OwnedTask(tokio::spawn(async move {
        while let Some(bytes) = ctrl_rx.recv().await {
            if let Ok(HostMsg::Direct(mut offer)) = framing::decode_known(&bytes[framing::PREFIX..])
            {
                // Make every Host candidate unreachable so only Host->Controller reverse QUIC can succeed
                offer.addrs = vec!["192.0.2.99:9999".parse().unwrap()];
                let _ = offers_tx.send(offer).await;
            }
        }
    }));

    started.notify_one();

    let (h_state, c_state) = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if host_paths.direct().is_some() && ctrl_paths.direct().is_some() {
                let h = host_debug.lock().unwrap().clone();
                let c = ctrl_debug.lock().unwrap().clone();
                if h.direct_peer_addr.is_some() && c.direct_peer_addr.is_some() {
                    break (h, c);
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for unidirectional Host->Controller reverse direct");

    assert_eq!(h_state.round, 1);
    assert!(
        h_state
            .direct_method
            .as_deref()
            .is_some_and(|m| m.starts_with("reverse_")),
        "expected reverse_* method on host, got {:?}",
        h_state.direct_method
    );
    assert!(
        c_state
            .direct_method
            .as_deref()
            .is_some_and(|m| m.starts_with("reverse_")),
        "expected reverse_* method on controller, got {:?}",
        c_state.direct_method
    );

    drop(ctrl_inbox);
    drop(host_inbox);
    drop(kf_tx);
    drop(_bulk_rx);
    drop(bridge_task);
    drop(ctrl_task);
    drop(host_task);
}

#[tokio::test]
async fn slow_system_tun_does_not_abort_low_latency_physical_bypass() {
    let runtime = quinn::default_runtime().expect("tokio runtime");
    let net = SimNetwork::new(
        SimNatMode::PortRestrictedCone,
        SimNatMode::PortRestrictedCone,
    );

    let host_sys_raw = SimUdpSocket::bind(Arc::clone(&net), true);
    let host_alt_raw = SimUdpSocket::bind(Arc::clone(&net), true);
    let ctrl_sys_raw = SimUdpSocket::bind(Arc::clone(&net), false);
    let ctrl_alt_raw = SimUdpSocket::bind(Arc::clone(&net), false);

    let bypass_blocked = Arc::new(AtomicBool::new(true));
    {
        let mut n = net.lock().unwrap();
        n.delays
            .insert((true, host_sys_raw.int_port), Duration::from_millis(80));
        n.delays
            .insert((false, ctrl_sys_raw.int_port), Duration::from_millis(80));
        n.delays
            .insert((true, host_alt_raw.int_port), Duration::from_millis(5));
        n.delays
            .insert((false, ctrl_alt_raw.int_port), Duration::from_millis(5));
        n.blocked
            .insert((true, host_alt_raw.int_port), bypass_blocked.clone());
        n.blocked
            .insert((false, ctrl_alt_raw.int_port), bypass_blocked.clone());
    }

    let wrap = |raw: Arc<SimUdpSocket>| {
        let (wrapped, punch) = socket::wrap_async(raw, None);
        let ep = Endpoint::new_with_abstract_socket(
            EndpointConfig::default(),
            None,
            wrapped,
            runtime.clone(),
        )
        .unwrap();
        (ep, punch)
    };
    let (host_sys_ep, host_sys_punch) = wrap(host_sys_raw);
    let (host_alt_ep, host_alt_punch) = wrap(host_alt_raw);
    let (ctrl_sys_ep, ctrl_sys_punch) = wrap(ctrl_sys_raw);
    let (ctrl_alt_ep, ctrl_alt_punch) = wrap(ctrl_alt_raw);

    let (host_relay, ctrl_relay) = quic_pair().await;
    let (hub, _hub_task) = DirectHub::start_with_alt(
        &host_sys_ep,
        &host_sys_punch,
        &host_relay,
        PathKind::System,
        Some(DirectTransport {
            endpoint: host_alt_ep,
            punch: host_alt_punch,
            kind: PathKind::PhysicalBypass,
        }),
        reflectors(),
    )
    .unwrap();
    hub.update_reflectors(reflectors());

    let host_paths = Paths::new(host_relay);
    let (host_sealer, mut host_opener) = test_lane(false);
    let host_datagrams = DatagramSender::new(1, host_paths.clone(), host_sealer);
    let (echo_tx, echoes) = mpsc::channel(32);
    let host_inbox = Inbox::new();
    let (out, mut ctrl_rx, _bulk_rx) = crate::host::queue::channel();
    let (answers_tx, answers_rx) = mpsc::channel(8);
    let (kf_tx, _) = mpsc::channel(4);
    let started = Arc::new(Notify::new());
    let host_debug = Arc::new(Mutex::new(HostDirectState::default()));
    let host_initial_obs = net
        .lock()
        .unwrap()
        .host
        .outbound(45000, reflectors()[0]);

    let host_task = OwnedTask(tokio::spawn(super::host::run(super::host::Session {
        prefer_direct: false,
        link: HostLink {
            hub: hub.clone(),
            observed: host_initial_obs,
        },
        peer_key: [0x11; 32],
        session_id: 1,
        paths: host_paths.clone(),
        datagrams: host_datagrams,
        echoes,
        feed: host_inbox.feed.clone(),
        out,
        answers: answers_rx,
        acks: Arc::new(OnceLock::new()),
        keyframe: kf_tx.downgrade(),
        started: started.clone(),
        debug: host_debug.clone(),
    })));

    let ctrl_paths = Paths::new(ctrl_relay);
    let ctrl_inbox = Inbox::new();
    let (offers_tx, offers_rx) = mpsc::channel(8);
    let ctrl_debug = Arc::new(Mutex::new(ControllerDirectState::default()));
    let ctrl_initial_obs = net
        .lock()
        .unwrap()
        .ctrl
        .outbound(45000, reflectors()[0]);

    let ans_tx_clone = answers_tx.clone();
    let ctrl_task = OwnedTask(tokio::spawn(super::controller::run(
        super::controller::Session {
            endpoint: ctrl_sys_ep,
            punch: ctrl_sys_punch,
            primary_kind: PathKind::System,
            alt: Some(DirectTransport {
                endpoint: ctrl_alt_ep,
                punch: ctrl_alt_punch,
                kind: PathKind::PhysicalBypass,
            }),
            hub: None,
            reflectors: Arc::new(Mutex::new(reflectors())),
            bypass_reflectors: Arc::new(Mutex::new(reflectors())),
            portmap: PortMapper::disabled(),
            peer_key: [0x22; 32],
            direct_hints: Arc::new(super::MemoryDirectPathStore::default()),
            session_id: 1,
            observed: ctrl_initial_obs,
            paths: ctrl_paths.clone(),
            feed: ctrl_inbox.feed.clone(),
            offers: offers_rx,
            answer: Box::new(move |offer: DirectOffer| {
                let _ = ans_tx_clone.try_send(offer);
            }),
            debug: ctrl_debug.clone(),
        },
    )));

    let bridge_task = OwnedTask(tokio::spawn(async move {
        while let Some(bytes) = ctrl_rx.recv().await {
            if let Ok(HostMsg::Direct(offer)) = framing::decode_known(&bytes[framing::PREFIX..]) {
                let _ = offers_tx.send(offer).await;
            }
        }
    }));

    let host_paths_echo = host_paths.clone();
    let mut ctrl_dgrams = ctrl_inbox.datagrams;
    let echo_task = OwnedTask(tokio::spawn(async move {
        while let Some((via, raw)) = ctrl_dgrams.recv().await {
            if let Some(airhand_proto::session::HostDatagram::Probe { t }) =
                crate::transport::open_datagram(&mut host_opener, &raw)
            {
                let delay = match via {
                    Via::Relay => Duration::from_millis(240),
                    Via::Direct | Via::DirectAlt => match host_paths_echo.direct_slot_kind(via) {
                        Some(PathKind::PhysicalBypass) => Duration::from_millis(10),
                        _ => Duration::from_millis(160),
                    },
                };
                let tx = echo_tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = tx.send((via, t)).await;
                });
            }
        }
    }));

    let unblock_task = OwnedTask(tokio::spawn({
        let bypass_blocked = bypass_blocked.clone();
        async move {
            // Exceed old CONNECT_RACE_GRACE (400ms) while remaining inside BYPASS_WAIT_GRACE (2500ms)
            tokio::time::sleep(Duration::from_millis(600)).await;
            bypass_blocked.store(false, Ordering::Relaxed);
        }
    }));

    started.notify_one();

    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if ctrl_paths.direct().is_some()
                && ctrl_paths.alt_direct().is_some()
                && host_paths.media_is_direct()
                && host_paths.active_direct_kind() == Some(PathKind::PhysicalBypass)
                && host_paths.alt_direct().is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for slow System TUN to yield primary to delayed PhysicalBypass");

    assert_eq!(
        ctrl_paths.active_direct_kind(),
        Some(PathKind::PhysicalBypass)
    );
    assert_eq!(
        ctrl_paths.alt_direct().map(|(_, k)| k),
        Some(PathKind::System)
    );
    assert_eq!(host_debug.lock().unwrap().round, 1);

    drop(unblock_task);
    drop(echo_task);
    drop(ctrl_inbox.audio);
    drop(ctrl_inbox.bulk);
    drop(ctrl_inbox.files);
    drop(ctrl_inbox.control);
    drop(ctrl_inbox.video);
    drop(kf_tx);
    drop(host_inbox);
    drop(bridge_task);
    drop(ctrl_task);
    drop(host_task);
}

#[tokio::test]
async fn background_upgrade_promotes_physical_bypass_without_dropping_live_system() {
    let runtime = quinn::default_runtime().expect("tokio runtime");
    let net = SimNetwork::new(
        SimNatMode::PortRestrictedCone,
        SimNatMode::PortRestrictedCone,
    );

    let host_sys_raw = SimUdpSocket::bind(Arc::clone(&net), true);
    let host_alt_raw = SimUdpSocket::bind(Arc::clone(&net), true);
    let ctrl_sys_raw = SimUdpSocket::bind(Arc::clone(&net), false);
    let ctrl_alt_raw = SimUdpSocket::bind(Arc::clone(&net), false);

    let bypass_blocked = Arc::new(AtomicBool::new(true));
    {
        let mut n = net.lock().unwrap();
        n.delays
            .insert((true, host_sys_raw.int_port), Duration::from_millis(100));
        n.delays
            .insert((false, ctrl_sys_raw.int_port), Duration::from_millis(100));
        n.delays
            .insert((true, host_alt_raw.int_port), Duration::from_millis(5));
        n.delays
            .insert((false, ctrl_alt_raw.int_port), Duration::from_millis(5));
        n.blocked
            .insert((true, host_alt_raw.int_port), bypass_blocked.clone());
        n.blocked
            .insert((false, ctrl_alt_raw.int_port), bypass_blocked.clone());
    }

    let wrap = |raw: Arc<SimUdpSocket>| {
        let (wrapped, punch) = socket::wrap_async(raw, None);
        let ep = Endpoint::new_with_abstract_socket(
            EndpointConfig::default(),
            None,
            wrapped,
            runtime.clone(),
        )
        .unwrap();
        (ep, punch)
    };
    let (host_sys_ep, host_sys_punch) = wrap(host_sys_raw);
    let (host_alt_ep, host_alt_punch) = wrap(host_alt_raw);
    let (ctrl_sys_ep, ctrl_sys_punch) = wrap(ctrl_sys_raw);
    let (ctrl_alt_ep, ctrl_alt_punch) = wrap(ctrl_alt_raw);

    let (host_relay, ctrl_relay) = quic_pair().await;
    let (hub, _hub_task) = DirectHub::start_with_alt(
        &host_sys_ep,
        &host_sys_punch,
        &host_relay,
        PathKind::System,
        Some(DirectTransport {
            endpoint: host_alt_ep,
            punch: host_alt_punch,
            kind: PathKind::PhysicalBypass,
        }),
        reflectors(),
    )
    .unwrap();
    hub.update_reflectors(reflectors());

    let host_paths = Paths::new(host_relay);
    let (host_sealer, mut host_opener) = test_lane(false);
    let host_datagrams = DatagramSender::new(1, host_paths.clone(), host_sealer);
    let (echo_tx, echoes) = mpsc::channel(32);
    let host_inbox = Inbox::new();
    let (out, mut ctrl_rx, _bulk_rx) = crate::host::queue::channel();
    let (answers_tx, answers_rx) = mpsc::channel(8);
    let (kf_tx, _) = mpsc::channel(4);
    let started = Arc::new(Notify::new());
    let host_debug = Arc::new(Mutex::new(HostDirectState::default()));
    let host_initial_obs = net
        .lock()
        .unwrap()
        .host
        .outbound(45000, reflectors()[0]);

    let host_task = OwnedTask(tokio::spawn(super::host::run(super::host::Session {
        prefer_direct: false,
        link: HostLink {
            hub: hub.clone(),
            observed: host_initial_obs,
        },
        peer_key: [0x11; 32],
        session_id: 1,
        paths: host_paths.clone(),
        datagrams: host_datagrams,
        echoes,
        feed: host_inbox.feed.clone(),
        out,
        answers: answers_rx,
        acks: Arc::new(OnceLock::new()),
        keyframe: kf_tx.downgrade(),
        started: started.clone(),
        debug: host_debug.clone(),
    })));

    let ctrl_paths = Paths::new(ctrl_relay);
    let ctrl_inbox = Inbox::new();
    let (offers_tx, offers_rx) = mpsc::channel(8);
    let ctrl_debug = Arc::new(Mutex::new(ControllerDirectState::default()));
    let ctrl_initial_obs = net
        .lock()
        .unwrap()
        .ctrl
        .outbound(45000, reflectors()[0]);

    let ans_tx_clone = answers_tx.clone();
    let ctrl_task = OwnedTask(tokio::spawn(super::controller::run(
        super::controller::Session {
            endpoint: ctrl_sys_ep,
            punch: ctrl_sys_punch,
            primary_kind: PathKind::System,
            alt: Some(DirectTransport {
                endpoint: ctrl_alt_ep,
                punch: ctrl_alt_punch,
                kind: PathKind::PhysicalBypass,
            }),
            hub: None,
            reflectors: Arc::new(Mutex::new(reflectors())),
            bypass_reflectors: Arc::new(Mutex::new(reflectors())),
            portmap: PortMapper::disabled(),
            peer_key: [0x22; 32],
            direct_hints: Arc::new(super::MemoryDirectPathStore::default()),
            session_id: 1,
            observed: ctrl_initial_obs,
            paths: ctrl_paths.clone(),
            feed: ctrl_inbox.feed.clone(),
            offers: offers_rx,
            answer: Box::new(move |offer: DirectOffer| {
                let _ = ans_tx_clone.try_send(offer);
            }),
            debug: ctrl_debug.clone(),
        },
    )));

    let bridge_task = OwnedTask(tokio::spawn(async move {
        while let Some(bytes) = ctrl_rx.recv().await {
            if let Ok(HostMsg::Direct(offer)) = framing::decode_known(&bytes[framing::PREFIX..]) {
                let _ = offers_tx.send(offer).await;
            }
        }
    }));

    let host_paths_echo = host_paths.clone();
    let mut ctrl_dgrams = ctrl_inbox.datagrams;
    let echo_task = OwnedTask(tokio::spawn(async move {
        while let Some((via, raw)) = ctrl_dgrams.recv().await {
            if let Some(airhand_proto::session::HostDatagram::Probe { t }) =
                crate::transport::open_datagram(&mut host_opener, &raw)
            {
                let delay = match via {
                    Via::Relay => Duration::from_millis(240),
                    Via::Direct | Via::DirectAlt => match host_paths_echo.direct_slot_kind(via) {
                        Some(PathKind::PhysicalBypass) => Duration::from_millis(10),
                        _ => Duration::from_millis(200),
                    },
                };
                let tx = echo_tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = tx.send((via, t)).await;
                });
            }
        }
    }));

    started.notify_one();

    // 1. Round 1 establishes only System direct path and activates media on it.
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if host_paths.media_is_direct()
                && host_paths.active_direct_kind() == Some(PathKind::System)
                && host_paths.alt_direct().is_none()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for Round 1 System direct path");

    // Let Round 1's full exploration & ROUND_FINALIZE_WINDOW (7.5s) settle before snapshotting
    // the settled live System connection and testing background upgrade in Round >= 2.
    tokio::time::sleep(Duration::from_secs(7)).await;
    assert!(host_paths.media_is_direct());
    assert_eq!(host_paths.active_direct_kind(), Some(PathKind::System));
    assert!(host_paths.alt_direct().is_none());

    let live_sys_id = host_paths
        .direct()
        .expect("live System direct conn")
        .stable_id();

    // 2. Unblock PhysicalBypass and wait for non-disruptive background upgrade
    bypass_blocked.store(false, Ordering::Relaxed);

    tokio::time::timeout(Duration::from_secs(18), async {
        loop {
            if host_paths.media_is_direct()
                && host_paths.active_direct_kind() == Some(PathKind::PhysicalBypass)
                && host_paths.alt_direct().is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for background upgrade to promote PhysicalBypass");

    let (standby_conn, standby_kind) = host_paths.alt_direct().expect("standby System slot");
    assert_eq!(standby_kind, PathKind::System);
    assert_eq!(
        standby_conn.stable_id(),
        live_sys_id,
        "live System connection must survive untouched as hot standby"
    );
    assert!(host_debug.lock().unwrap().round >= 2);
    assert!(ctrl_paths.direct().is_some() && ctrl_paths.alt_direct().is_some());

    drop(echo_task);
    drop(ctrl_inbox.audio);
    drop(ctrl_inbox.bulk);
    drop(ctrl_inbox.files);
    drop(ctrl_inbox.control);
    drop(ctrl_inbox.video);
    drop(kf_tx);
    drop(host_inbox);
    drop(bridge_task);
    drop(ctrl_task);
    drop(host_task);
}

#[tokio::test]
async fn cross_paired_slow_vpn_does_not_block_unknown_nat_birthday_bypass_upgrade() {
    check_cross_paired_bypass(true).await;
}

#[tokio::test]
async fn unknown_nat_dual_transport_can_bypass_on_first_round() {
    check_cross_paired_bypass(false).await;
}

async fn check_cross_paired_bypass(block_first: bool) {
    const HOST_VPN_PUB: Ipv4Addr = Ipv4Addr::new(111, 91, 17, 91);
    const CTRL_VPN_PUB: Ipv4Addr = Ipv4Addr::new(195, 245, 242, 152);
    const HOST_VPN_PRIV: Ipv4Addr = Ipv4Addr::new(10, 10, 1, 2);
    const CTRL_VPN_PRIV: Ipv4Addr = Ipv4Addr::new(10, 20, 1, 2);

    #[derive(Debug)]
    struct DualPathNet {
        block_physical_pair: bool,
        host_phys: NatBox,
        host_vpn: NatBox,
        ctrl_phys: NatBox,
        ctrl_vpn: NatBox,
        reflector: SocketAddr,
    }

    impl DualPathNet {
        fn new(reflector: SocketAddr) -> Arc<Mutex<Self>> {
            Arc::new(Mutex::new(Self {
                block_physical_pair: false,
                host_phys: NatBox::new(
                    SimNatMode::SymmetricRand(BIRTHDAY_RANGE),
                    HOST_PUB_IP,
                    HOST_PRIV_IP,
                ),
                host_vpn: NatBox::new(SimNatMode::FullCone, HOST_VPN_PUB, HOST_VPN_PRIV),
                ctrl_phys: NatBox::new(
                    SimNatMode::PortRestrictedCone,
                    CTRL_PUB_IP,
                    CTRL_PRIV_IP,
                ),
                ctrl_vpn: NatBox::new(SimNatMode::FullCone, CTRL_VPN_PUB, CTRL_VPN_PRIV),
                reflector,
            }))
        }

        fn send(
            &mut self,
            from_host: bool,
            is_vpn: bool,
            int_port: u16,
            dst: SocketAddr,
            payload: &[u8],
        ) -> Option<PendingDelivery> {
            let dst = super::canonical(dst);
            let mapped_src = match (from_host, is_vpn) {
                (true, false) => self.host_phys.outbound(int_port, dst),
                (true, true) => self.host_vpn.outbound(int_port, dst),
                (false, false) => self.ctrl_phys.outbound(int_port, dst),
                (false, true) => self.ctrl_vpn.outbound(int_port, dst),
            };

            if dst == self.reflector {
                if let Some(nonce) = ReflexPacket::decode_request(payload) {
                    let resp = ReflexPacket::encode_response(nonce, mapped_src);
                    match (from_host, is_vpn) {
                        (true, false) => self.host_phys.inbound(dst, mapped_src.port(), &resp),
                        (true, true) => self.host_vpn.inbound(dst, mapped_src.port(), &resp),
                        (false, false) => self.ctrl_phys.inbound(dst, mapped_src.port(), &resp),
                        (false, true) => self.ctrl_vpn.inbound(dst, mapped_src.port(), &resp),
                    }
                }
                return None;
            }

            if self.block_physical_pair && !is_vpn
                && dst.ip() == IpAddr::V4(if from_host { CTRL_PUB_IP } else { HOST_PUB_IP })
            {
                return None;
            }
            let src_delay = if is_vpn {
                Duration::from_millis(if from_host { 200 } else { 140 })
            } else {
                Duration::from_millis(5)
            };

            if from_host {
                let (dst_is_vpn, resolved) = if dst.ip() == IpAddr::V4(CTRL_PUB_IP) {
                    (false, self.ctrl_phys.resolve_inbound(mapped_src, dst.port()))
                } else if dst.ip() == IpAddr::V4(CTRL_VPN_PUB) {
                    (true, self.ctrl_vpn.resolve_inbound(mapped_src, dst.port()))
                } else {
                    return None;
                };
                let (_, tx) = resolved?;
                let dst_delay = Duration::from_millis(if dst_is_vpn { 140 } else { 5 });
                Some((tx, mapped_src, payload.to_vec(), src_delay.max(dst_delay)))
            } else {
                let (dst_is_vpn, resolved) = if dst.ip() == IpAddr::V4(HOST_PUB_IP) {
                    (false, self.host_phys.resolve_inbound(mapped_src, dst.port()))
                } else if dst.ip() == IpAddr::V4(HOST_VPN_PUB) {
                    (true, self.host_vpn.resolve_inbound(mapped_src, dst.port()))
                } else {
                    return None;
                };
                let (_, tx) = resolved?;
                let dst_delay = Duration::from_millis(if dst_is_vpn { 200 } else { 5 });
                Some((tx, mapped_src, payload.to_vec(), src_delay.max(dst_delay)))
            }
        }
    }

    struct DualSimSocket {
        net: Arc<Mutex<DualPathNet>>,
        from_host: bool,
        is_vpn: bool,
        int_port: u16,
        local: SocketAddr,
        rx: Mutex<mpsc::UnboundedReceiver<(SocketAddr, Vec<u8>)>>,
    }

    impl std::fmt::Debug for DualSimSocket {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("DualSimSocket")
                .field("from_host", &self.from_host)
                .field("is_vpn", &self.is_vpn)
                .field("local", &self.local)
                .finish()
        }
    }

    impl DualSimSocket {
        fn bind(net: Arc<Mutex<DualPathNet>>, from_host: bool, is_vpn: bool) -> Arc<Self> {
            let (int_port, local, rx) = {
                let mut n = net.lock().unwrap();
                let box_ref = match (from_host, is_vpn) {
                    (true, false) => &mut n.host_phys,
                    (true, true) => &mut n.host_vpn,
                    (false, false) => &mut n.ctrl_phys,
                    (false, true) => &mut n.ctrl_vpn,
                };
                let (port, rx) = box_ref.alloc_socket();
                let local = box_ref.bind_addr(port);
                (port, local, rx)
            };
            Arc::new(Self {
                net,
                from_host,
                is_vpn,
                int_port,
                local,
                rx: Mutex::new(rx),
            })
        }
    }

    impl AsyncUdpSocket for DualSimSocket {
        fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
            Box::pin(SimPoller)
        }

        fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
            let delivery = self.net.lock().unwrap().send(
                self.from_host,
                self.is_vpn,
                self.int_port,
                transmit.destination,
                transmit.contents,
            );
            if let Some((tx, from, data, delay)) = delivery {
                if delay.is_zero() {
                    let _ = tx.send((from, data));
                } else {
                    tokio::spawn(async move {
                        tokio::time::sleep(delay).await;
                        let _ = tx.send((from, data));
                    });
                }
            }
            Ok(())
        }

        fn poll_recv(
            &self,
            cx: &mut Context<'_>,
            bufs: &mut [IoSliceMut<'_>],
            meta: &mut [RecvMeta],
        ) -> Poll<io::Result<usize>> {
            if bufs.is_empty() || meta.is_empty() {
                return Poll::Ready(Ok(0));
            }
            let mut rx = self.rx.lock().unwrap();
            match rx.poll_recv(cx) {
                Poll::Ready(Some((from, data))) => {
                    let n = data.len().min(bufs[0].len());
                    bufs[0][..n].copy_from_slice(&data[..n]);
                    meta[0] = RecvMeta {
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

    #[derive(Debug)]
    struct DualAuxSpawner {
        net: Arc<Mutex<DualPathNet>>,
        from_host: bool,
        is_vpn: bool,
    }

    impl AuxSpawner for DualAuxSpawner {
        fn bind_aux(&self) -> io::Result<(Arc<dyn AsyncUdpSocket>, SocketAddr)> {
            let sock = DualSimSocket::bind(Arc::clone(&self.net), self.from_host, self.is_vpn);
            let local = sock.local;
            Ok((sock, local))
        }

        fn spray_range(&self) -> Option<RangeInclusive<u16>> {
            Some(BIRTHDAY_RANGE)
        }
    }

    let single_reflector = vec![reflectors()[0]];
    let runtime = quinn::default_runtime().expect("tokio runtime");
    let net = DualPathNet::new(single_reflector[0]);

    net.lock().unwrap().block_physical_pair = block_first;
    let mk_ep = |from_host: bool, is_vpn: bool| {
        let raw = DualSimSocket::bind(Arc::clone(&net), from_host, is_vpn);
        let spawner = (!is_vpn).then(|| {
            Arc::new(DualAuxSpawner {
                net: Arc::clone(&net),
                from_host,
                is_vpn,
            }) as Arc<dyn AuxSpawner>
        });
        let (wrapped, punch) = socket::wrap_async(raw, spawner);
        let ep = Endpoint::new_with_abstract_socket(
            EndpointConfig::default(),
            None,
            wrapped,
            runtime.clone(),
        )
        .unwrap();
        (ep, punch)
    };

    let (host_phys_ep, host_phys_punch) = mk_ep(true, false);
    let (host_vpn_ep, host_vpn_punch) = mk_ep(true, true);
    let (ctrl_phys_ep, ctrl_phys_punch) = mk_ep(false, false);
    let (ctrl_vpn_ep, ctrl_vpn_punch) = mk_ep(false, true);

    let (host_relay, ctrl_relay) = quic_pair().await;
    let (hub, _hub_task) = DirectHub::start_with_alt(
        &host_phys_ep,
        &host_phys_punch,
        &host_relay,
        PathKind::PhysicalBypass,
        Some(DirectTransport {
            endpoint: host_vpn_ep,
            punch: host_vpn_punch,
            kind: PathKind::System,
        }),
        single_reflector.clone(),
    )
    .unwrap();
    hub.update_reflectors(single_reflector.clone());
    hub.update_bypass_reflectors(single_reflector.clone());

    let host_paths = Paths::new(host_relay);
    let (host_sealer, mut host_opener) = test_lane(false);
    let host_datagrams = DatagramSender::new(1, host_paths.clone(), host_sealer);
    let (echo_tx, echoes) = mpsc::channel(32);
    let host_inbox = Inbox::new();
    let (out, mut ctrl_rx, _bulk_rx) = crate::host::queue::channel();
    let (answers_tx, answers_rx) = mpsc::channel(8);
    let (kf_tx, _) = mpsc::channel(4);
    let started = Arc::new(Notify::new());
    let host_debug = Arc::new(Mutex::new(HostDirectState::default()));
    let host_initial_obs = net
        .lock()
        .unwrap()
        .host_phys
        .outbound(45000, single_reflector[0]);

    let host_task = OwnedTask(tokio::spawn(super::host::run(super::host::Session {
        prefer_direct: false,
        link: HostLink {
            hub: hub.clone(),
            observed: host_initial_obs,
        },
        peer_key: [0x11; 32],
        session_id: 1,
        paths: host_paths.clone(),
        datagrams: host_datagrams,
        echoes,
        feed: host_inbox.feed.clone(),
        out,
        answers: answers_rx,
        acks: Arc::new(OnceLock::new()),
        keyframe: kf_tx.downgrade(),
        started: started.clone(),
        debug: host_debug.clone(),
    })));

    let ctrl_paths = Paths::new(ctrl_relay);
    let ctrl_inbox = Inbox::new();
    let (offers_tx, offers_rx) = mpsc::channel(8);
    let ctrl_debug = Arc::new(Mutex::new(ControllerDirectState::default()));
    let ctrl_initial_obs = net
        .lock()
        .unwrap()
        .ctrl_phys
        .outbound(45000, single_reflector[0]);

    let ans_tx_clone = answers_tx.clone();
    let ctrl_task = OwnedTask(tokio::spawn(super::controller::run(
        super::controller::Session {
            endpoint: ctrl_phys_ep,
            punch: ctrl_phys_punch,
            primary_kind: PathKind::PhysicalBypass,
            alt: Some(DirectTransport {
                endpoint: ctrl_vpn_ep,
                punch: ctrl_vpn_punch,
                kind: PathKind::System,
            }),
            hub: None,
            reflectors: Arc::new(Mutex::new(single_reflector.clone())),
            bypass_reflectors: Arc::new(Mutex::new(single_reflector.clone())),
            portmap: PortMapper::disabled(),
            peer_key: [0x22; 32],
            direct_hints: Arc::new(super::MemoryDirectPathStore::default()),
            session_id: 1,
            observed: ctrl_initial_obs,
            paths: ctrl_paths.clone(),
            feed: ctrl_inbox.feed.clone(),
            offers: offers_rx,
            answer: Box::new(move |offer: DirectOffer| {
                let _ = ans_tx_clone.try_send(offer);
            }),
            debug: ctrl_debug.clone(),
        },
    )));

    let bridge_net = Arc::clone(&net);
    let bridge_task = OwnedTask(tokio::spawn(async move {
        while let Some(bytes) = ctrl_rx.recv().await {
            if let Ok(HostMsg::Direct(offer)) = framing::decode_known(&bytes[framing::PREFIX..]) {
                if offer.round > 1 {
                    bridge_net.lock().unwrap().block_physical_pair = false;
                }
                let _ = offers_tx.send(offer).await;
            }
        }
    }));

    let host_paths_echo = host_paths.clone();
    let mut ctrl_dgrams = ctrl_inbox.datagrams;
    let echo_task = OwnedTask(tokio::spawn(async move {
        while let Some((via, raw)) = ctrl_dgrams.recv().await {
            if let Some(airhand_proto::session::HostDatagram::Probe { t }) =
                crate::transport::open_datagram(&mut host_opener, &raw)
            {
                let delay = match via {
                    Via::Relay => Duration::from_millis(500),
                    Via::Direct | Via::DirectAlt => {
                        let slot_kind = host_paths_echo.direct_slot_kind(via);
                        let slot_ip = host_paths_echo
                            .direct_slot(via)
                            .map(|c| super::canonical(c.remote_address()).ip());
                        if slot_kind == Some(PathKind::PhysicalBypass)
                            && slot_ip == Some(IpAddr::V4(CTRL_PUB_IP))
                        {
                            Duration::from_millis(10)
                        } else {
                            Duration::from_millis(280)
                        }
                    }
                };
                let tx = echo_tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = tx.send((via, t)).await;
                });
            }
        }
    }));

    started.notify_one();

    // Allow the system route to carry media while physical probes run.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if host_paths.direct().is_some() && ctrl_paths.direct().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for Round 1 cross-paired direct path");

    tokio::time::timeout(Duration::from_secs(35), async {
        loop {
            let host_on_true_bypass = host_paths.media_is_direct()
                && host_paths.active_direct_kind() == Some(PathKind::PhysicalBypass)
                && host_paths
                    .direct()
                    .is_some_and(|c| super::canonical(c.remote_address()).ip() == IpAddr::V4(CTRL_PUB_IP));
            let ctrl_has_true_bypass = [Via::Direct, Via::DirectAlt].into_iter().any(|via| {
                ctrl_paths.direct_slot_kind(via) == Some(PathKind::PhysicalBypass)
                    && ctrl_paths
                        .direct_slot(via)
                        .is_some_and(|c| super::canonical(c.remote_address()).ip() == IpAddr::V4(HOST_PUB_IP))
            });
            if host_on_true_bypass && ctrl_has_true_bypass {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for true PhysicalBypass <-> PhysicalBypass birthday upgrade");

    let h = host_debug.lock().unwrap().clone();
    assert_eq!(h.nat_type.as_deref(), Some("unknown"));
    if block_first {
        assert!(h.round >= 2);
    } else {
        assert_eq!(h.round, 1);
    }
    assert_eq!(h.active_direct_kind.as_deref(), Some("physical_bypass"));

    drop(echo_task);
    drop(ctrl_inbox.audio);
    drop(ctrl_inbox.bulk);
    drop(ctrl_inbox.files);
    drop(ctrl_inbox.control);
    drop(ctrl_inbox.video);
    drop(kf_tx);
    drop(host_inbox);
    drop(bridge_task);
    drop(ctrl_task);
    drop(host_task);
}

#[tokio::test]
async fn exhaustive_round_does_not_terminate_early_and_picks_fastest_of_all_paths() {
    const HOST_SYS_IP: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 10);
    const HOST_BYPASS_SLOW_IP: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 11);
    const HOST_BYPASS_FAST_IP: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 12);
    const CTRL_SYS_IP: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 20);
    const CTRL_BYPASS_SLOW_IP: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 21);
    const CTRL_BYPASS_FAST_IP: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 22);
    const HOST_SLOW_PORT: u16 = 45001;
    const HOST_FAST_PORT: u16 = 45002;
    const CTRL_SLOW_PORT: u16 = 46001;
    const CTRL_FAST_PORT: u16 = 46002;

    #[derive(Debug)]
    struct ExhaustiveNet {
        host_sys_tx: Option<mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>>,
        host_bypass_tx: Option<mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>>,
        ctrl_sys_tx: Option<mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>>,
        ctrl_bypass_tx: Option<mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>>,
        fast_blocked: Arc<AtomicBool>,
        reflector: SocketAddr,
    }

    impl ExhaustiveNet {
        fn send(&mut self, from_host: bool, is_bypass: bool, dst: SocketAddr, payload: &[u8]) {
            let dst = super::canonical(dst);
            if dst == self.reflector {
                if let Some(nonce) = ReflexPacket::decode_request(payload) {
                    let (src_addr, tx) = match (from_host, is_bypass) {
                        (true, false) => (
                            SocketAddr::new(IpAddr::V4(HOST_SYS_IP), HOST_SLOW_PORT),
                            self.host_sys_tx.clone(),
                        ),
                        (true, true) => (
                            SocketAddr::new(IpAddr::V4(HOST_BYPASS_SLOW_IP), HOST_SLOW_PORT),
                            self.host_bypass_tx.clone(),
                        ),
                        (false, false) => (
                            SocketAddr::new(IpAddr::V4(CTRL_SYS_IP), CTRL_SLOW_PORT),
                            self.ctrl_sys_tx.clone(),
                        ),
                        (false, true) => (
                            SocketAddr::new(IpAddr::V4(CTRL_BYPASS_SLOW_IP), CTRL_SLOW_PORT),
                            self.ctrl_bypass_tx.clone(),
                        ),
                    };
                    if let Some(tx) = tx {
                        let resp = ReflexPacket::encode_response(nonce, src_addr);
                        let _ = tx.send((dst, resp.to_vec()));
                    }
                }
                return;
            }

            let route = if from_host {
                match (is_bypass, dst.ip()) {
                    (false, IpAddr::V4(CTRL_SYS_IP)) => Some((
                        self.ctrl_sys_tx.clone(),
                        SocketAddr::new(IpAddr::V4(HOST_SYS_IP), HOST_SLOW_PORT),
                        Duration::from_millis(60),
                    )),
                    (true, IpAddr::V4(CTRL_BYPASS_SLOW_IP)) => Some((
                        self.ctrl_bypass_tx.clone(),
                        SocketAddr::new(IpAddr::V4(HOST_BYPASS_SLOW_IP), HOST_SLOW_PORT),
                        Duration::from_millis(45),
                    )),
                    (true, IpAddr::V4(CTRL_BYPASS_FAST_IP))
                        if !self.fast_blocked.load(Ordering::Relaxed) =>
                    {
                        Some((
                            self.ctrl_bypass_tx.clone(),
                            SocketAddr::new(IpAddr::V4(HOST_BYPASS_FAST_IP), HOST_FAST_PORT),
                            Duration::from_millis(5),
                        ))
                    }
                    _ => None,
                }
            } else {
                match (is_bypass, dst.ip()) {
                    (false, IpAddr::V4(HOST_SYS_IP)) => Some((
                        self.host_sys_tx.clone(),
                        SocketAddr::new(IpAddr::V4(CTRL_SYS_IP), CTRL_SLOW_PORT),
                        Duration::from_millis(60),
                    )),
                    (true, IpAddr::V4(HOST_BYPASS_SLOW_IP)) => Some((
                        self.host_bypass_tx.clone(),
                        SocketAddr::new(IpAddr::V4(CTRL_BYPASS_SLOW_IP), CTRL_SLOW_PORT),
                        Duration::from_millis(45),
                    )),
                    (true, IpAddr::V4(HOST_BYPASS_FAST_IP))
                        if !self.fast_blocked.load(Ordering::Relaxed) =>
                    {
                        Some((
                            self.host_bypass_tx.clone(),
                            SocketAddr::new(IpAddr::V4(CTRL_BYPASS_FAST_IP), CTRL_FAST_PORT),
                            Duration::from_millis(5),
                        ))
                    }
                    _ => None,
                }
            };

            if let Some((Some(tx), src, delay)) = route {
                let data = payload.to_vec();
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = tx.send((src, data));
                });
            }
        }
    }

    #[derive(Debug)]
    struct ExSock {
        net: Arc<Mutex<ExhaustiveNet>>,
        from_host: bool,
        is_bypass: bool,
        local: SocketAddr,
        rx: Mutex<mpsc::UnboundedReceiver<(SocketAddr, Vec<u8>)>>,
    }

    impl ExSock {
        fn bind(net: Arc<Mutex<ExhaustiveNet>>, from_host: bool, is_bypass: bool) -> Arc<Self> {
            let (tx, rx) = mpsc::unbounded_channel();
            let (local_ip, port) = {
                let mut n = net.lock().unwrap();
                match (from_host, is_bypass) {
                    (true, false) => {
                        n.host_sys_tx = Some(tx);
                        (Ipv4Addr::new(10, 10, 0, 2), HOST_SLOW_PORT)
                    }
                    (true, true) => {
                        n.host_bypass_tx = Some(tx);
                        (Ipv4Addr::new(10, 10, 0, 3), HOST_SLOW_PORT)
                    }
                    (false, false) => {
                        n.ctrl_sys_tx = Some(tx);
                        (Ipv4Addr::new(10, 20, 0, 2), CTRL_SLOW_PORT)
                    }
                    (false, true) => {
                        n.ctrl_bypass_tx = Some(tx);
                        (Ipv4Addr::new(10, 20, 0, 3), CTRL_SLOW_PORT)
                    }
                }
            };
            Arc::new(Self {
                net,
                from_host,
                is_bypass,
                local: SocketAddr::new(IpAddr::V4(local_ip), port),
                rx: Mutex::new(rx),
            })
        }
    }

    impl AsyncUdpSocket for ExSock {
        fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
            Box::pin(SimPoller)
        }

        fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
            self.net
                .lock()
                .unwrap()
                .send(self.from_host, self.is_bypass, transmit.destination, transmit.contents);
            Ok(())
        }

        fn poll_recv(
            &self,
            cx: &mut Context<'_>,
            bufs: &mut [IoSliceMut<'_>],
            meta: &mut [RecvMeta],
        ) -> Poll<io::Result<usize>> {
            if bufs.is_empty() || meta.is_empty() {
                return Poll::Ready(Ok(0));
            }
            let mut rx = self.rx.lock().unwrap();
            match rx.poll_recv(cx) {
                Poll::Ready(Some((from, data))) => {
                    let n = data.len().min(bufs[0].len());
                    bufs[0][..n].copy_from_slice(&data[..n]);
                    meta[0] = RecvMeta {
                        addr: from,
                        len: n,
                        stride: n,
                        ecn: None,
                        dst_ip: None,
                    };
                    Poll::Ready(Ok(1))
                }
                Poll::Ready(None) | Poll::Pending => Poll::Pending,
            }
        }

        fn local_addr(&self) -> io::Result<SocketAddr> {
            Ok(self.local)
        }
    }

    let refls = vec![reflectors()[0]];
    let fast_blocked = Arc::new(AtomicBool::new(true));
    let net = Arc::new(Mutex::new(ExhaustiveNet {
        host_sys_tx: None,
        host_bypass_tx: None,
        ctrl_sys_tx: None,
        ctrl_bypass_tx: None,
        fast_blocked: fast_blocked.clone(),
        reflector: refls[0],
    }));

    let runtime = quinn::default_runtime().expect("tokio runtime");
    let wrap = |raw: Arc<ExSock>| {
        let (wrapped, punch) = socket::wrap_async(raw, None);
        let ep = Endpoint::new_with_abstract_socket(
            EndpointConfig::default(),
            None,
            wrapped,
            runtime.clone(),
        )
        .unwrap();
        (ep, punch)
    };
    let (host_sys_ep, host_sys_punch) = wrap(ExSock::bind(Arc::clone(&net), true, false));
    let (host_bypass_ep, host_bypass_punch) = wrap(ExSock::bind(Arc::clone(&net), true, true));
    let (ctrl_sys_ep, ctrl_sys_punch) = wrap(ExSock::bind(Arc::clone(&net), false, false));
    let (ctrl_bypass_ep, ctrl_bypass_punch) = wrap(ExSock::bind(Arc::clone(&net), false, true));

    let (host_relay, ctrl_relay) = quic_pair().await;
    let (hub, _hub_task) = DirectHub::start_with_alt(
        &host_sys_ep,
        &host_sys_punch,
        &host_relay,
        PathKind::System,
        Some(DirectTransport {
            endpoint: host_bypass_ep,
            punch: host_bypass_punch,
            kind: PathKind::PhysicalBypass,
        }),
        refls.clone(),
    )
    .unwrap();
    hub.update_reflectors(refls.clone());
    hub.update_bypass_reflectors(refls.clone());

    let host_paths = Paths::new(host_relay);
    let (host_sealer, mut host_opener) = test_lane(false);
    let host_datagrams = DatagramSender::new(1, host_paths.clone(), host_sealer);
    let (echo_tx, echoes) = mpsc::channel(32);
    let host_inbox = Inbox::new();
    let (out, mut ctrl_rx, _bulk_rx) = crate::host::queue::channel();
    let (answers_tx, answers_rx) = mpsc::channel(8);
    let (kf_tx, _) = mpsc::channel(4);
    let started = Arc::new(Notify::new());
    let host_debug = Arc::new(Mutex::new(HostDirectState::default()));

    let host_task = OwnedTask(tokio::spawn(super::host::run(super::host::Session {
        prefer_direct: false,
        link: HostLink {
            hub: hub.clone(),
            observed: SocketAddr::new(IpAddr::V4(HOST_BYPASS_SLOW_IP), HOST_SLOW_PORT),
        },
        peer_key: [0x11; 32],
        session_id: 1,
        paths: host_paths.clone(),
        datagrams: host_datagrams,
        echoes,
        feed: host_inbox.feed.clone(),
        out,
        answers: answers_rx,
        acks: Arc::new(OnceLock::new()),
        keyframe: kf_tx.downgrade(),
        started: started.clone(),
        debug: host_debug.clone(),
    })));

    let ctrl_paths = Paths::new(ctrl_relay);
    let ctrl_inbox = Inbox::new();
    let (offers_tx, offers_rx) = mpsc::channel(8);
    let ctrl_debug = Arc::new(Mutex::new(ControllerDirectState::default()));

    let ans_tx_clone = answers_tx.clone();
    let ctrl_task = OwnedTask(tokio::spawn(super::controller::run(
        super::controller::Session {
            endpoint: ctrl_sys_ep,
            punch: ctrl_sys_punch,
            primary_kind: PathKind::System,
            alt: Some(DirectTransport {
                endpoint: ctrl_bypass_ep,
                punch: ctrl_bypass_punch,
                kind: PathKind::PhysicalBypass,
            }),
            hub: None,
            reflectors: Arc::new(Mutex::new(refls.clone())),
            bypass_reflectors: Arc::new(Mutex::new(refls.clone())),
            portmap: PortMapper::disabled(),
            peer_key: [0x22; 32],
            direct_hints: Arc::new(super::MemoryDirectPathStore::default()),
            session_id: 1,
            observed: SocketAddr::new(IpAddr::V4(CTRL_BYPASS_SLOW_IP), CTRL_SLOW_PORT),
            paths: ctrl_paths.clone(),
            feed: ctrl_inbox.feed.clone(),
            offers: offers_rx,
            answer: Box::new(move |mut offer: DirectOffer| {
                offer.addrs.push(SocketAddr::new(
                    IpAddr::V4(CTRL_BYPASS_FAST_IP),
                    CTRL_FAST_PORT,
                ));
                let _ = ans_tx_clone.try_send(offer);
            }),
            debug: ctrl_debug.clone(),
        },
    )));

    let bridge_task = OwnedTask(tokio::spawn(async move {
        while let Some(bytes) = ctrl_rx.recv().await {
            if let Ok(HostMsg::Direct(mut offer)) = framing::decode_known(&bytes[framing::PREFIX..])
            {
                offer.addrs.push(SocketAddr::new(
                    IpAddr::V4(HOST_BYPASS_FAST_IP),
                    HOST_FAST_PORT,
                ));
                let _ = offers_tx.send(offer).await;
            }
        }
    }));

    let host_paths_echo = host_paths.clone();
    let mut ctrl_dgrams = ctrl_inbox.datagrams;
    let echo_task = OwnedTask(tokio::spawn(async move {
        while let Some((via, raw)) = ctrl_dgrams.recv().await {
            if let Some(airhand_proto::session::HostDatagram::Probe { t }) =
                crate::transport::open_datagram(&mut host_opener, &raw)
            {
                let delay = match via {
                    Via::Relay => Duration::from_millis(240),
                    Via::Direct | Via::DirectAlt => {
                        let slot_kind = host_paths_echo.direct_slot_kind(via);
                        let slot_ip = host_paths_echo
                            .direct_slot(via)
                            .map(|c| super::canonical(c.remote_address()).ip());
                        match (slot_kind, slot_ip) {
                            (Some(PathKind::PhysicalBypass), Some(IpAddr::V4(CTRL_BYPASS_FAST_IP))) => {
                                Duration::from_millis(10)
                            }
                            (Some(PathKind::PhysicalBypass), _) => Duration::from_millis(90),
                            _ => Duration::from_millis(120),
                        }
                    }
                };
                let tx = echo_tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = tx.send((via, t)).await;
                });
            }
        }
    }));

    let unblock_task = OwnedTask(tokio::spawn({
        let fast_blocked = fast_blocked.clone();
        async move {
            // Unblock fastest PhysicalBypass path at t=1200ms after both System (120ms RTT)
            // and BypassSlow (90ms RTT) have connected; exhaustive exploration must wait and pick it in Round 1.
            tokio::time::sleep(Duration::from_millis(1200)).await;
            fast_blocked.store(false, Ordering::Relaxed);
        }
    }));

    started.notify_one();

    // 1. Provisional fast-connect must attach before fast_blocked unblocks at t=1200ms.
    tokio::time::timeout(Duration::from_millis(1000), async {
        loop {
            if ctrl_paths.direct().is_some() && host_paths.direct().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("provisional direct path must attach before full exploration completes");
    assert!(
        fast_blocked.load(Ordering::Relaxed),
        "provisional direct path should attach while fastest path is still blocked"
    );

    // 2. Full Round 1 exploration must still finish and promote the fastest PhysicalBypass path.
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let host_fast = host_paths.media_is_direct()
                && host_paths.active_direct_kind() == Some(PathKind::PhysicalBypass)
                && host_paths
                    .direct()
                    .is_some_and(|c| super::canonical(c.remote_address()).ip() == IpAddr::V4(CTRL_BYPASS_FAST_IP));
            let ctrl_fast = ctrl_paths.active_direct_kind() == Some(PathKind::PhysicalBypass)
                && ctrl_paths
                    .direct()
                    .is_some_and(|c| super::canonical(c.remote_address()).ip() == IpAddr::V4(HOST_BYPASS_FAST_IP));
            if host_fast && ctrl_fast && host_paths.alt_direct().is_some() && ctrl_paths.alt_direct().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for exhaustive Round 1 comparison to choose fastest PhysicalBypass path");

    assert_eq!(host_debug.lock().unwrap().round, 1);

    drop(unblock_task);
    drop(echo_task);
    drop(ctrl_inbox.audio);
    drop(ctrl_inbox.bulk);
    drop(ctrl_inbox.files);
    drop(ctrl_inbox.control);
    drop(ctrl_inbox.video);
    drop(kf_tx);
    drop(host_inbox);
    drop(bridge_task);
    drop(ctrl_task);
    drop(host_task);
}

#[tokio::test]
async fn remembered_optimal_path_is_prioritized_on_reconnect_while_full_check_still_runs() {
    use super::{DirectPathStore, MemoryDirectPathStore};

    const HOST_SYS_IP: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 30);
    const HOST_BYPASS_A_IP: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 31);
    const HOST_BYPASS_B_IP: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 32);
    const CTRL_SYS_IP: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 40);
    const CTRL_BYPASS_A_IP: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 41);
    const CTRL_BYPASS_B_IP: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 42);
    const HOST_A_PORT: u16 = 47001;
    const HOST_B_PORT: u16 = 47002;
    const CTRL_A_PORT: u16 = 48001;
    const CTRL_B_PORT: u16 = 48002;

    #[derive(Debug)]
    struct HintNet {
        host_sys_tx: Option<mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>>,
        host_bypass_tx: Option<mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>>,
        ctrl_sys_tx: Option<mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>>,
        ctrl_bypass_tx: Option<mpsc::UnboundedSender<(SocketAddr, Vec<u8>)>>,
        b_blocked: Arc<AtomicBool>,
        reflector: SocketAddr,
    }

    impl HintNet {
        fn send(&mut self, from_host: bool, is_bypass: bool, dst: SocketAddr, payload: &[u8]) {
            let dst = super::canonical(dst);
            if dst == self.reflector {
                if let Some(nonce) = ReflexPacket::decode_request(payload) {
                    let (src_addr, tx) = match (from_host, is_bypass) {
                        (true, false) => (
                            SocketAddr::new(IpAddr::V4(HOST_SYS_IP), HOST_A_PORT),
                            self.host_sys_tx.clone(),
                        ),
                        (true, true) => (
                            SocketAddr::new(IpAddr::V4(HOST_BYPASS_A_IP), HOST_A_PORT),
                            self.host_bypass_tx.clone(),
                        ),
                        (false, false) => (
                            SocketAddr::new(IpAddr::V4(CTRL_SYS_IP), CTRL_A_PORT),
                            self.ctrl_sys_tx.clone(),
                        ),
                        (false, true) => (
                            SocketAddr::new(IpAddr::V4(CTRL_BYPASS_A_IP), CTRL_A_PORT),
                            self.ctrl_bypass_tx.clone(),
                        ),
                    };
                    if let Some(tx) = tx {
                        let resp = ReflexPacket::encode_response(nonce, src_addr);
                        let _ = tx.send((dst, resp.to_vec()));
                    }
                }
                return;
            }

            let route = if from_host {
                match (is_bypass, dst.ip()) {
                    (false, IpAddr::V4(CTRL_SYS_IP)) => Some((
                        self.ctrl_sys_tx.clone(),
                        SocketAddr::new(IpAddr::V4(HOST_SYS_IP), HOST_A_PORT),
                        Duration::from_millis(60),
                    )),
                    (true, IpAddr::V4(CTRL_BYPASS_A_IP)) => Some((
                        self.ctrl_bypass_tx.clone(),
                        SocketAddr::new(IpAddr::V4(HOST_BYPASS_A_IP), HOST_A_PORT),
                        Duration::from_millis(20),
                    )),
                    (true, IpAddr::V4(CTRL_BYPASS_B_IP))
                        if !self.b_blocked.load(Ordering::Relaxed) =>
                    {
                        Some((
                            self.ctrl_bypass_tx.clone(),
                            SocketAddr::new(IpAddr::V4(HOST_BYPASS_B_IP), HOST_B_PORT),
                            Duration::from_millis(4),
                        ))
                    }
                    _ => None,
                }
            } else {
                match (is_bypass, dst.ip()) {
                    (false, IpAddr::V4(HOST_SYS_IP)) => Some((
                        self.host_sys_tx.clone(),
                        SocketAddr::new(IpAddr::V4(CTRL_SYS_IP), CTRL_A_PORT),
                        Duration::from_millis(60),
                    )),
                    (true, IpAddr::V4(HOST_BYPASS_A_IP)) => Some((
                        self.host_bypass_tx.clone(),
                        SocketAddr::new(IpAddr::V4(CTRL_BYPASS_A_IP), CTRL_A_PORT),
                        Duration::from_millis(20),
                    )),
                    (true, IpAddr::V4(HOST_BYPASS_B_IP))
                        if !self.b_blocked.load(Ordering::Relaxed) =>
                    {
                        Some((
                            self.host_bypass_tx.clone(),
                            SocketAddr::new(IpAddr::V4(CTRL_BYPASS_B_IP), CTRL_B_PORT),
                            Duration::from_millis(4),
                        ))
                    }
                    _ => None,
                }
            };

            if let Some((Some(tx), src, delay)) = route {
                let data = payload.to_vec();
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = tx.send((src, data));
                });
            }
        }
    }

    #[derive(Debug)]
    struct HintSock {
        net: Arc<Mutex<HintNet>>,
        from_host: bool,
        is_bypass: bool,
        local: SocketAddr,
        rx: Mutex<mpsc::UnboundedReceiver<(SocketAddr, Vec<u8>)>>,
    }

    impl HintSock {
        fn bind(net: Arc<Mutex<HintNet>>, from_host: bool, is_bypass: bool) -> Arc<Self> {
            let (tx, rx) = mpsc::unbounded_channel();
            let (local_ip, port) = {
                let mut n = net.lock().unwrap();
                match (from_host, is_bypass) {
                    (true, false) => {
                        n.host_sys_tx = Some(tx);
                        (Ipv4Addr::new(10, 30, 0, 2), HOST_A_PORT)
                    }
                    (true, true) => {
                        n.host_bypass_tx = Some(tx);
                        (Ipv4Addr::new(10, 30, 0, 3), HOST_A_PORT)
                    }
                    (false, false) => {
                        n.ctrl_sys_tx = Some(tx);
                        (Ipv4Addr::new(10, 40, 0, 2), CTRL_A_PORT)
                    }
                    (false, true) => {
                        n.ctrl_bypass_tx = Some(tx);
                        (Ipv4Addr::new(10, 40, 0, 3), CTRL_A_PORT)
                    }
                }
            };
            Arc::new(Self {
                net,
                from_host,
                is_bypass,
                local: SocketAddr::new(IpAddr::V4(local_ip), port),
                rx: Mutex::new(rx),
            })
        }
    }

    impl AsyncUdpSocket for HintSock {
        fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
            Box::pin(SimPoller)
        }

        fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
            self.net
                .lock()
                .unwrap()
                .send(self.from_host, self.is_bypass, transmit.destination, transmit.contents);
            Ok(())
        }

        fn poll_recv(
            &self,
            cx: &mut Context<'_>,
            bufs: &mut [IoSliceMut<'_>],
            meta: &mut [RecvMeta],
        ) -> Poll<io::Result<usize>> {
            if bufs.is_empty() || meta.is_empty() {
                return Poll::Ready(Ok(0));
            }
            let mut rx = self.rx.lock().unwrap();
            match rx.poll_recv(cx) {
                Poll::Ready(Some((from, data))) => {
                    let n = data.len().min(bufs[0].len());
                    bufs[0][..n].copy_from_slice(&data[..n]);
                    meta[0] = RecvMeta {
                        addr: from,
                        len: n,
                        stride: n,
                        ecn: None,
                        dst_ip: None,
                    };
                    Poll::Ready(Ok(1))
                }
                Poll::Ready(None) | Poll::Pending => Poll::Pending,
            }
        }

        fn local_addr(&self) -> io::Result<SocketAddr> {
            Ok(self.local)
        }
    }

    let refls = vec![reflectors()[0]];
    let runtime = quinn::default_runtime().expect("tokio runtime");
    let wrap = |raw: Arc<HintSock>| {
        let (wrapped, punch) = socket::wrap_async(raw, None);
        let ep = Endpoint::new_with_abstract_socket(
            EndpointConfig::default(),
            None,
            wrapped,
            runtime.clone(),
        )
        .unwrap();
        (ep, punch)
    };

    let host_hints: Arc<dyn DirectPathStore> = Arc::new(MemoryDirectPathStore::default());
    let ctrl_hints: Arc<dyn DirectPathStore> = Arc::new(MemoryDirectPathStore::default());
    let host_key = [0xA1; 32];
    let ctrl_key = [0xB2; 32];

    // -------- Session 1: BYPASS_A (40ms) beats SYS (120ms) while BYPASS_B (8ms) is blocked --------
    {
        let b_blocked = Arc::new(AtomicBool::new(true));
        let net = Arc::new(Mutex::new(HintNet {
            host_sys_tx: None,
            host_bypass_tx: None,
            ctrl_sys_tx: None,
            ctrl_bypass_tx: None,
            b_blocked,
            reflector: refls[0],
        }));

        let (host_sys_ep, host_sys_punch) = wrap(HintSock::bind(Arc::clone(&net), true, false));
        let (host_bypass_ep, host_bypass_punch) =
            wrap(HintSock::bind(Arc::clone(&net), true, true));
        let (ctrl_sys_ep, ctrl_sys_punch) = wrap(HintSock::bind(Arc::clone(&net), false, false));
        let (ctrl_bypass_ep, ctrl_bypass_punch) =
            wrap(HintSock::bind(Arc::clone(&net), false, true));

        let (host_relay, ctrl_relay) = quic_pair().await;
        let (hub, _hub_task) = DirectHub::start_with_alt(
            &host_sys_ep,
            &host_sys_punch,
            &host_relay,
            PathKind::System,
            Some(DirectTransport {
                endpoint: host_bypass_ep,
                punch: host_bypass_punch,
                kind: PathKind::PhysicalBypass,
            }),
            refls.clone(),
        )
        .unwrap();
        hub.set_direct_hints(host_hints.clone());
        hub.update_reflectors(refls.clone());
        hub.update_bypass_reflectors(refls.clone());

        let host_paths = Paths::new(host_relay);
        let (host_sealer, mut host_opener) = test_lane(false);
        let host_datagrams = DatagramSender::new(1, host_paths.clone(), host_sealer);
        let (echo_tx, echoes) = mpsc::channel(32);
        let host_inbox = Inbox::new();
        let (out, mut ctrl_rx, _bulk_rx) = crate::host::queue::channel();
        let (answers_tx, answers_rx) = mpsc::channel(8);
        let (kf_tx, _kf_rx) = mpsc::channel(4);
        let started = Arc::new(Notify::new());
        let host_debug = Arc::new(Mutex::new(HostDirectState::default()));

        let host_task = OwnedTask(tokio::spawn(super::host::run(super::host::Session {
            prefer_direct: false,
            link: HostLink {
                hub: hub.clone(),
                observed: SocketAddr::new(IpAddr::V4(HOST_BYPASS_A_IP), HOST_A_PORT),
            },
            peer_key: ctrl_key,
            session_id: 1,
            paths: host_paths.clone(),
            datagrams: host_datagrams,
            echoes,
            feed: host_inbox.feed.clone(),
            out,
            answers: answers_rx,
            acks: Arc::new(OnceLock::new()),
            keyframe: kf_tx.downgrade(),
            started: started.clone(),
            debug: host_debug.clone(),
        })));

        let ctrl_paths = Paths::new(ctrl_relay);
        let ctrl_inbox = Inbox::new();
        let (offers_tx, offers_rx) = mpsc::channel(8);
        let ctrl_debug = Arc::new(Mutex::new(ControllerDirectState::default()));

        let ans_tx_clone = answers_tx.clone();
        let ctrl_task = OwnedTask(tokio::spawn(super::controller::run(
            super::controller::Session {
                endpoint: ctrl_sys_ep,
                punch: ctrl_sys_punch,
                primary_kind: PathKind::System,
                alt: Some(DirectTransport {
                    endpoint: ctrl_bypass_ep,
                    punch: ctrl_bypass_punch,
                    kind: PathKind::PhysicalBypass,
                }),
                hub: None,
                reflectors: Arc::new(Mutex::new(refls.clone())),
                bypass_reflectors: Arc::new(Mutex::new(refls.clone())),
                portmap: PortMapper::disabled(),
                peer_key: host_key,
                direct_hints: ctrl_hints.clone(),
                session_id: 1,
                observed: SocketAddr::new(IpAddr::V4(CTRL_BYPASS_A_IP), CTRL_A_PORT),
                paths: ctrl_paths.clone(),
                feed: ctrl_inbox.feed.clone(),
                offers: offers_rx,
                answer: Box::new(move |offer: DirectOffer| {
                    let _ = ans_tx_clone.try_send(offer);
                }),
                debug: ctrl_debug.clone(),
            },
        )));

        let bridge_task = OwnedTask(tokio::spawn(async move {
            while let Some(bytes) = ctrl_rx.recv().await {
                if let Ok(HostMsg::Direct(offer)) =
                    framing::decode_known(&bytes[framing::PREFIX..])
                {
                    let _ = offers_tx.send(offer).await;
                }
            }
        }));

        let host_paths_echo = host_paths.clone();
        let mut ctrl_dgrams = ctrl_inbox.datagrams;
        let echo_task = OwnedTask(tokio::spawn(async move {
            while let Some((via, raw)) = ctrl_dgrams.recv().await {
                if let Some(airhand_proto::session::HostDatagram::Probe { t }) =
                    crate::transport::open_datagram(&mut host_opener, &raw)
                {
                    let delay = match via {
                        Via::Relay => Duration::from_millis(240),
                        Via::Direct | Via::DirectAlt => {
                            let slot_kind = host_paths_echo.direct_slot_kind(via);
                            let slot_ip = host_paths_echo
                                .direct_slot(via)
                                .map(|c| super::canonical(c.remote_address()).ip());
                            match (slot_kind, slot_ip) {
                                (
                                    Some(PathKind::PhysicalBypass),
                                    Some(IpAddr::V4(CTRL_BYPASS_A_IP)),
                                ) => Duration::from_millis(40),
                                _ => Duration::from_millis(120),
                            }
                        }
                    };
                    let tx = echo_tx.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(delay).await;
                        let _ = tx.send((via, t)).await;
                    });
                }
            }
        }));

        started.notify_one();

        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let c_saved = ctrl_hints.load(&host_key).is_some_and(|h| {
                    h.kind == PathKind::PhysicalBypass
                        && super::canonical(h.peer_addr).ip() == IpAddr::V4(HOST_BYPASS_A_IP)
                });
                let h_saved = host_hints.load(&ctrl_key).is_some_and(|h| {
                    h.kind == PathKind::PhysicalBypass
                        && super::canonical(h.peer_addr).ip() == IpAddr::V4(CTRL_BYPASS_A_IP)
                });
                if c_saved && h_saved {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "Session 1 must persist BYPASS_A: c_hint={:?}, h_hint={:?}, host_direct={:?}, host_alt={:?}, ctrl_direct={:?}, ctrl_alt={:?}, host_dbg={:?}, ctrl_dbg={:?}",
                ctrl_hints.load(&host_key),
                host_hints.load(&ctrl_key),
                host_paths.direct().map(|c| c.remote_address()),
                host_paths.alt_direct().map(|(c, k)| (c.remote_address(), k)),
                ctrl_paths.direct().map(|c| c.remote_address()),
                ctrl_paths.alt_direct().map(|(c, k)| (c.remote_address(), k)),
                *host_debug.lock().unwrap(),
                *ctrl_debug.lock().unwrap(),
            );
        });

        drop(echo_task);
        drop(ctrl_inbox.audio);
        drop(ctrl_inbox.bulk);
        drop(ctrl_inbox.files);
        drop(ctrl_inbox.control);
        drop(ctrl_inbox.video);
        drop(kf_tx);
        drop(host_inbox);
        drop(bridge_task);
        drop(ctrl_task);
        drop(host_task);
    }

    // -------- Session 2: Remembered BYPASS_A connects first; full check promotes delayed BYPASS_B --------
    {
        let b_blocked = Arc::new(AtomicBool::new(true));
        let net = Arc::new(Mutex::new(HintNet {
            host_sys_tx: None,
            host_bypass_tx: None,
            ctrl_sys_tx: None,
            ctrl_bypass_tx: None,
            b_blocked: b_blocked.clone(),
            reflector: refls[0],
        }));

        let (host_sys_ep, host_sys_punch) = wrap(HintSock::bind(Arc::clone(&net), true, false));
        let (host_bypass_ep, host_bypass_punch) =
            wrap(HintSock::bind(Arc::clone(&net), true, true));
        let (ctrl_sys_ep, ctrl_sys_punch) = wrap(HintSock::bind(Arc::clone(&net), false, false));
        let (ctrl_bypass_ep, ctrl_bypass_punch) =
            wrap(HintSock::bind(Arc::clone(&net), false, true));

        let (host_relay, ctrl_relay) = quic_pair().await;
        let (hub, _hub_task) = DirectHub::start_with_alt(
            &host_sys_ep,
            &host_sys_punch,
            &host_relay,
            PathKind::System,
            Some(DirectTransport {
                endpoint: host_bypass_ep,
                punch: host_bypass_punch,
                kind: PathKind::PhysicalBypass,
            }),
            refls.clone(),
        )
        .unwrap();
        hub.set_direct_hints(host_hints.clone());
        hub.update_reflectors(refls.clone());
        hub.update_bypass_reflectors(refls.clone());

        let host_paths = Paths::new(host_relay);
        let (host_sealer, mut host_opener) = test_lane(false);
        let host_datagrams = DatagramSender::new(2, host_paths.clone(), host_sealer);
        let (echo_tx, echoes) = mpsc::channel(32);
        let host_inbox = Inbox::new();
        let (out, mut ctrl_rx, _bulk_rx) = crate::host::queue::channel();
        let (answers_tx, answers_rx) = mpsc::channel(8);
        let (kf_tx, _kf_rx) = mpsc::channel(4);
        let started = Arc::new(Notify::new());
        let host_debug = Arc::new(Mutex::new(HostDirectState::default()));

        let host_task = OwnedTask(tokio::spawn(super::host::run(super::host::Session {
            prefer_direct: false,
            link: HostLink {
                hub: hub.clone(),
                observed: SocketAddr::new(IpAddr::V4(HOST_BYPASS_A_IP), HOST_A_PORT),
            },
            peer_key: ctrl_key,
            session_id: 2,
            paths: host_paths.clone(),
            datagrams: host_datagrams,
            echoes,
            feed: host_inbox.feed.clone(),
            out,
            answers: answers_rx,
            acks: Arc::new(OnceLock::new()),
            keyframe: kf_tx.downgrade(),
            started: started.clone(),
            debug: host_debug.clone(),
        })));

        let ctrl_paths = Paths::new(ctrl_relay);
        let ctrl_inbox = Inbox::new();
        let (offers_tx, offers_rx) = mpsc::channel(8);
        let ctrl_debug = Arc::new(Mutex::new(ControllerDirectState::default()));

        let ans_tx_clone = answers_tx.clone();
        let ctrl_task = OwnedTask(tokio::spawn(super::controller::run(
            super::controller::Session {
                endpoint: ctrl_sys_ep,
                punch: ctrl_sys_punch,
                primary_kind: PathKind::System,
                alt: Some(DirectTransport {
                    endpoint: ctrl_bypass_ep,
                    punch: ctrl_bypass_punch,
                    kind: PathKind::PhysicalBypass,
                }),
                hub: None,
                reflectors: Arc::new(Mutex::new(refls.clone())),
                bypass_reflectors: Arc::new(Mutex::new(refls.clone())),
                portmap: PortMapper::disabled(),
                peer_key: host_key,
                direct_hints: ctrl_hints.clone(),
                session_id: 2,
                observed: SocketAddr::new(IpAddr::V4(CTRL_BYPASS_A_IP), CTRL_A_PORT),
                paths: ctrl_paths.clone(),
                feed: ctrl_inbox.feed.clone(),
                offers: offers_rx,
                answer: Box::new(move |mut offer: DirectOffer| {
                    // Place SYS first so only the saved hint prioritizes BYPASS_A.
                    let ctrl_sys = SocketAddr::new(IpAddr::V4(CTRL_SYS_IP), CTRL_A_PORT);
                    let ctrl_a = SocketAddr::new(IpAddr::V4(CTRL_BYPASS_A_IP), CTRL_A_PORT);
                    let ctrl_b = SocketAddr::new(IpAddr::V4(CTRL_BYPASS_B_IP), CTRL_B_PORT);
                    offer.addrs = vec![ctrl_sys, ctrl_a, ctrl_b];
                    let _ = ans_tx_clone.try_send(offer);
                }),
                debug: ctrl_debug.clone(),
            },
        )));

        let bridge_task = OwnedTask(tokio::spawn(async move {
            while let Some(bytes) = ctrl_rx.recv().await {
                if let Ok(HostMsg::Direct(mut offer)) =
                    framing::decode_known(&bytes[framing::PREFIX..])
                {
                    let host_sys = SocketAddr::new(IpAddr::V4(HOST_SYS_IP), HOST_A_PORT);
                    let host_a = SocketAddr::new(IpAddr::V4(HOST_BYPASS_A_IP), HOST_A_PORT);
                    let host_b = SocketAddr::new(IpAddr::V4(HOST_BYPASS_B_IP), HOST_B_PORT);
                    offer.addrs = vec![host_sys, host_a, host_b];
                    let _ = offers_tx.send(offer).await;
                }
            }
        }));

        let host_paths_echo = host_paths.clone();
        let mut ctrl_dgrams = ctrl_inbox.datagrams;
        let echo_task = OwnedTask(tokio::spawn(async move {
            while let Some((via, raw)) = ctrl_dgrams.recv().await {
                if let Some(airhand_proto::session::HostDatagram::Probe { t }) =
                    crate::transport::open_datagram(&mut host_opener, &raw)
                {
                    let delay = match via {
                        Via::Relay => Duration::from_millis(240),
                        Via::Direct | Via::DirectAlt => {
                            let slot_kind = host_paths_echo.direct_slot_kind(via);
                            let slot_ip = host_paths_echo
                                .direct_slot(via)
                                .map(|c| super::canonical(c.remote_address()).ip());
                            match (slot_kind, slot_ip) {
                                (
                                    Some(PathKind::PhysicalBypass),
                                    Some(IpAddr::V4(CTRL_BYPASS_B_IP)),
                                ) => Duration::from_millis(8),
                                (
                                    Some(PathKind::PhysicalBypass),
                                    Some(IpAddr::V4(CTRL_BYPASS_A_IP)),
                                ) => Duration::from_millis(40),
                                _ => Duration::from_millis(120),
                            }
                        }
                    };
                    let tx = echo_tx.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(delay).await;
                        let _ = tx.send((via, t)).await;
                    });
                }
            }
        }));

        let unblock_task = OwnedTask(tokio::spawn({
            let b_blocked = b_blocked.clone();
            async move {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                b_blocked.store(false, Ordering::Relaxed);
            }
        }));

        started.notify_one();

        // 1. Provisional reconnect must prioritize remembered BYPASS_A before BYPASS_B unblocks.
        tokio::time::timeout(Duration::from_millis(1000), async {
            loop {
                let ctrl_on_a = ctrl_paths.active_direct_kind() == Some(PathKind::PhysicalBypass)
                    && ctrl_paths.direct().is_some_and(|c| {
                        super::canonical(c.remote_address()).ip() == IpAddr::V4(HOST_BYPASS_A_IP)
                    });
                let host_on_a = host_paths
                    .direct()
                    .is_some_and(|c| {
                        super::canonical(c.remote_address()).ip() == IpAddr::V4(CTRL_BYPASS_A_IP)
                    });
                if ctrl_on_a && host_on_a {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("reconnect must provisionally prioritize remembered BYPASS_A first");
        assert!(
            b_blocked.load(Ordering::Relaxed),
            "remembered BYPASS_A must attach while BYPASS_B is still blocked"
        );

        // 2. Exhaustive Round 1 check must still run, find delayed BYPASS_B, promote it, and update hints.
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let host_on_b = host_paths.media_is_direct()
                    && host_paths.active_direct_kind() == Some(PathKind::PhysicalBypass)
                    && host_paths.direct().is_some_and(|c| {
                        super::canonical(c.remote_address()).ip() == IpAddr::V4(CTRL_BYPASS_B_IP)
                    });
                let ctrl_on_b = ctrl_paths.active_direct_kind() == Some(PathKind::PhysicalBypass)
                    && ctrl_paths.direct().is_some_and(|c| {
                        super::canonical(c.remote_address()).ip() == IpAddr::V4(HOST_BYPASS_B_IP)
                    });
                let c_updated = ctrl_hints.load(&host_key).is_some_and(|h| {
                    h.kind == PathKind::PhysicalBypass
                        && super::canonical(h.peer_addr).ip() == IpAddr::V4(HOST_BYPASS_B_IP)
                });
                let h_updated = host_hints.load(&ctrl_key).is_some_and(|h| {
                    h.kind == PathKind::PhysicalBypass
                        && super::canonical(h.peer_addr).ip() == IpAddr::V4(CTRL_BYPASS_B_IP)
                });
                if host_on_b && ctrl_on_b && c_updated && h_updated {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("full exploration on reconnect must still discover BYPASS_B, promote it, and update hints");

        assert_eq!(host_debug.lock().unwrap().round, 1);

        drop(unblock_task);
        drop(echo_task);
        drop(ctrl_inbox.audio);
        drop(ctrl_inbox.bulk);
        drop(ctrl_inbox.files);
        drop(ctrl_inbox.control);
        drop(ctrl_inbox.video);
        drop(kf_tx);
        drop(host_inbox);
        drop(bridge_task);
        drop(ctrl_task);
        drop(host_task);
    }
}


