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
use airhand_proto::session::{DIRECT_CAP_BIDIR, DirectOffer, HostMsg};
use airhand_proto::{framing, session::MAX_DIRECT_ADDRS};
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, Endpoint, EndpointConfig, UdpPoller};
use tokio::sync::{Notify, mpsc};

use super::host::{DirectHub, HostLink};
use super::portmap::PortMapper;
use super::punch::{LEGACY_PUNCH, PUNCH_MAGIC};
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
    payload == LEGACY_PUNCH || (payload.len() >= PUNCH_MAGIC.len() && payload[..4] == PUNCH_MAGIC)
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
    strip_nat_for_legacy: bool,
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
        link: HostLink {
            hub: hub.clone(),
            observed: host_initial_obs,
        },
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
            session_id: 1,
            observed: ctrl_initial_obs,
            paths: ctrl_paths.clone(),
            feed: ctrl_inbox.feed.clone(),
            offers: offers_rx,
            answer: Box::new(move |mut offer: DirectOffer| {
                if strip_nat_for_legacy {
                    offer.nat = None;
                }
                let _ = ans_tx_clone.try_send(offer);
            }),
            debug: ctrl_debug.clone(),
        },
    )));

    let bridge_task = OwnedTask(tokio::spawn(async move {
        while let Some(bytes) = ctrl_rx.recv().await {
            if let Ok(HostMsg::Direct(mut offer)) = framing::decode_known(&bytes[framing::PREFIX..])
            {
                if strip_nat_for_legacy {
                    offer.nat = None;
                }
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
        false,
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
        false,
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
        false,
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
        false,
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
        false,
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
        false,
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
        false,
    )
    .await;
    assert!(hd && cd);
    assert_eq!(h.nat_type.as_deref(), Some("symmetric_rand"));
    assert_eq!(c.nat_type.as_deref(), Some("cone"));
    assert!(h.round >= 2);
    assert_eq!(h.direct_method.as_deref(), Some("birthday_host"));
}

#[tokio::test]
async fn legacy_three_field_peer_compat_succeeds() {
    let (h, _c, hd, cd) = run_nat_scenario(
        SimNatMode::PortRestrictedCone,
        SimNatMode::PortRestrictedCone,
        None,
        true,
    )
    .await;
    assert!(hd && cd);
    assert_eq!(h.round, 1);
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
        link: HostLink {
            hub: hub.clone(),
            observed: host_initial_obs,
        },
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
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("timed out waiting for dual direct hot-standby slots");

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
        link: HostLink {
            hub: hub.clone(),
            observed: host_initial_obs,
        },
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
        link: HostLink {
            hub: hub.clone(),
            observed: host_initial_obs,
        },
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
        ctrl_paths.direct_slot_kind(Via::Direct),
        Some(PathKind::PhysicalBypass)
    );
    assert_eq!(
        ctrl_paths.direct_slot_kind(Via::DirectAlt),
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
        link: HostLink {
            hub: hub.clone(),
            observed: host_initial_obs,
        },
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

    let live_sys_id = host_paths
        .direct()
        .expect("live System direct conn")
        .stable_id();

    // Let Round 1's DUAL_ATTACH_WINDOW (5s) settle so upgrade happens via background upgrade
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(host_paths.direct().unwrap().stable_id(), live_sys_id);
    assert!(host_paths.alt_direct().is_none());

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
async fn legacy_non_bidir_peer_compat_succeeds() {
    let runtime = quinn::default_runtime().expect("tokio runtime");
    let net = SimNetwork::new(
        SimNatMode::PortRestrictedCone,
        SimNatMode::PortRestrictedCone,
    );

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
        link: HostLink {
            hub: hub.clone(),
            observed: host_initial_obs,
        },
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
            session_id: 1,
            observed: ctrl_initial_obs,
            paths: ctrl_paths.clone(),
            feed: ctrl_inbox.feed.clone(),
            offers: offers_rx,
            answer: Box::new(move |mut offer: DirectOffer| {
                if let Some(ref mut n) = offer.nat {
                    n.caps &= !DIRECT_CAP_BIDIR;
                }
                let _ = ans_tx_clone.try_send(offer);
            }),
            debug: ctrl_debug.clone(),
        },
    )));

    let offers_seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let offers_seen_bridge = offers_seen.clone();
    let bridge_task = OwnedTask(tokio::spawn(async move {
        while let Some(bytes) = ctrl_rx.recv().await {
            if let Ok(HostMsg::Direct(mut offer)) = framing::decode_known(&bytes[framing::PREFIX..])
            {
                if let Some(ref mut n) = offer.nat {
                    n.caps &= !DIRECT_CAP_BIDIR;
                }
                offers_seen_bridge.fetch_add(1, Ordering::Relaxed);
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
    .expect("timed out waiting for non-bidir legacy peer direct path");

    assert_eq!(h_state.round, 1);
    assert!(
        !h_state
            .direct_method
            .as_deref()
            .unwrap_or_default()
            .starts_with("reverse_")
    );
    assert!(
        !c_state
            .direct_method
            .as_deref()
            .unwrap_or_default()
            .starts_with("reverse_")
    );

    // Ensure non-bidir peers do NOT emit background upgrade offers
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert_eq!(offers_seen.load(Ordering::Relaxed), 1);
    assert!(host_paths.direct().is_some() && ctrl_paths.direct().is_some());

    drop(ctrl_inbox);
    drop(host_inbox);
    drop(kf_tx);
    drop(_bulk_rx);
    drop(bridge_task);
    drop(ctrl_task);
    drop(host_task);
}

