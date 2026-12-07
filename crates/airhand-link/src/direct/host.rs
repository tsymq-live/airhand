use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use airhand_proto::SessionLane;
use airhand_proto::session::{
    DIRECT_CAP_BIRTHDAY, DIRECT_CAP_DISCO, DirectOffer, HostDatagram, HostMsg,
};
use anyhow::{Context, Result};
use quinn::{Connection, Endpoint, RecvStream};
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use super::birthday::{host_probe, spray_ports};
use super::nat::{NatKind, NatProfile, probe_nat};
use super::portmap::PortMapper;
use super::punch::{
    LEGACY_PUNCH, PunchKind, PunchPacket, derive_token, sequential_ports,
};
use super::select::{PROBE_EVERY, Selector, Switch};
use super::tls::{self, Cert};
use super::{
    Punch, Via, candidates, canonical, is_local_or_private, is_same_lan, order_peer_candidates,
    usable,
};
use crate::clock::now_us;
use crate::debug::{HostDirectState, canonical_addr};
use crate::host::{Acks, Outbox, Request};
use crate::lanes::{Feed, accept_direct, open_lane};
use crate::paths::{DatagramSender, Paths};
use crate::tasks::OwnedTask;

const MAX_ARRIVING: usize = 24;
const EXPECT_QUEUE: usize = 8;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(9);
const FAST_PUNCH_EVERY: Duration = Duration::from_millis(80);
const FAST_PUNCHES: usize = 8;
const SLOW_PUNCH_EVERY: Duration = Duration::from_millis(250);
const MAX_SEQ_TARGETS: usize = 16;
const RETRY_AFTER_LOSS: Duration = Duration::from_secs(2);
const RETRY_AFTER_FAILURE: [Duration; 2] = [Duration::from_secs(4), Duration::from_secs(12)];
const TOPOLOGY_CHECK_EVERY: Duration = Duration::from_secs(20);
const TOPOLOGY_RETRY_AFTER: Duration = Duration::from_secs(120);

#[derive(Default)]
struct HubState {
    offering: usize,
    expecting: HashMap<[u8; 32], mpsc::Sender<Connection>>,
}

pub struct DirectHub {
    endpoint: Endpoint,
    punch: Punch,
    relay: Connection,
    cert: Cert,
    state: Mutex<HubState>,
    expected: Notify,
    reflectors: Mutex<Vec<SocketAddr>>,
    portmap: Arc<PortMapper>,
}

#[derive(Clone)]
pub struct HostLink {
    pub hub: Arc<DirectHub>,
    pub observed: SocketAddr,
}

struct Offering(Arc<DirectHub>);

impl Drop for Offering {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().offering -= 1;
    }
}

struct Expecting(Arc<DirectHub>, [u8; 32], mpsc::Sender<Connection>);

impl Drop for Expecting {
    fn drop(&mut self) {
        let mut st = self.0.state.lock().unwrap();
        if st
            .expecting
            .get(&self.1)
            .is_some_and(|cur| cur.same_channel(&self.2))
        {
            st.expecting.remove(&self.1);
        }
    }
}

impl DirectHub {
    pub fn start(
        endpoint: &Endpoint,
        punch: &Punch,
        relay: &Connection,
    ) -> Result<(Arc<Self>, OwnedTask<()>)> {
        let cert = Cert::generate()?;
        endpoint.set_server_config(Some(tls::server_config(&cert)?));
        let portmap = Self::init_portmap(endpoint, punch);
        let initial_reflectors = vec![canonical(relay.remote_address())];
        let hub = Arc::new(Self {
            endpoint: endpoint.clone(),
            punch: punch.clone(),
            relay: relay.clone(),
            cert,
            state: Mutex::default(),
            expected: Notify::new(),
            reflectors: Mutex::new(initial_reflectors),
            portmap,
        });
        let task = OwnedTask(tokio::spawn(hub.clone().accept()));
        Ok((hub, task))
    }

    fn init_portmap(endpoint: &Endpoint, punch: &Punch) -> Arc<PortMapper> {
        if !punch.is_active() {
            return PortMapper::disabled();
        }
        #[cfg(test)]
        if punch.aux_spawner().is_some() {
            return PortMapper::disabled();
        }
        match endpoint.local_addr() {
            Ok(local) if local.port() != 0 => PortMapper::start(local.port()),
            _ => PortMapper::disabled(),
        }
    }

    pub(crate) fn update_reflectors(&self, addrs: Vec<SocketAddr>) {
        let mut guard = self.reflectors.lock().unwrap();
        let mut next = vec![canonical(self.relay.remote_address())];
        for raw in addrs {
            let addr = canonical(raw);
            if addr.port() != 0 && !next.contains(&addr) {
                next.push(addr);
            }
        }
        *guard = next;
    }

    fn reflectors(&self) -> Vec<SocketAddr> {
        self.reflectors.lock().unwrap().clone()
    }

    fn offering(self: &Arc<Self>) -> Offering {
        self.state.lock().unwrap().offering += 1;
        Offering(self.clone())
    }

    fn expect(self: &Arc<Self>, controller: [u8; 32]) -> (mpsc::Receiver<Connection>, Expecting) {
        let (tx, rx) = mpsc::channel(EXPECT_QUEUE);
        self.state.lock().unwrap().expecting.insert(controller, tx.clone());
        self.expected.notify_waiters();
        (rx, Expecting(self.clone(), controller, tx))
    }

    async fn accept(self: Arc<Self>) {
        let arriving = Arc::new(Semaphore::new(MAX_ARRIVING));
        let mut tasks = JoinSet::new();
        while let Some(incoming) = self.endpoint.accept().await {
            while tasks.try_join_next().is_some() {}
            let wanted = self.state.lock().unwrap().offering > 0;
            let permit = arriving.clone().try_acquire_owned();
            let (true, Ok(permit)) = (wanted, permit) else {
                incoming.refuse();
                continue;
            };
            let hub = self.clone();
            tasks.spawn(async move {
                let _permit = permit;
                let from = incoming.remote_address();
                match tokio::time::timeout(CONNECT_TIMEOUT, hub.arrive(incoming)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => debug!(%from, "refused a direct connection: {e:#}"),
                    Err(_) => debug!(%from, "a direct connection isn't expected by any session"),
                }
            });
        }
    }

    async fn arrive(&self, incoming: quinn::Incoming) -> Result<()> {
        let conn = incoming.accept()?.await?;
        let fp = tls::peer_fingerprint(&conn).context("no client certificate")?;
        loop {
            let expected = self.expected.notified();
            tokio::pin!(expected);
            expected.as_mut().enable();
            let to = self.state.lock().unwrap().expecting.get(&fp).cloned();
            if let Some(to) = to {
                return to.send(conn).await.ok().context("the session ended");
            }
            expected.await;
        }
    }
}

pub(crate) struct Session {
    pub link: HostLink,
    pub session_id: u64,
    pub paths: Paths,
    pub datagrams: DatagramSender,
    pub echoes: mpsc::Receiver<(Via, u64)>,
    pub feed: Feed,
    pub out: Outbox,
    pub answers: mpsc::Receiver<DirectOffer>,
    pub acks: Arc<OnceLock<Arc<dyn Acks>>>,
    pub keyframe: mpsc::WeakSender<Request>,
    pub started: Arc<Notify>,
    pub debug: Arc<Mutex<HostDirectState>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BirthdayRole {
    None,
    SprayAsCone,
    ProbeAsSymmetric,
}

fn select_host_birthday_role(
    host_kind: NatKind,
    ctrl_kind: NatKind,
    round: u32,
    both_birthday: bool,
) -> BirthdayRole {
    if !both_birthday || round < 2 {
        return BirthdayRole::None;
    }
    if (host_kind.is_symmetric() && ctrl_kind.is_symmetric())
        || (host_kind.is_cone_like() && ctrl_kind.is_cone_like())
    {
        return BirthdayRole::None;
    }
    if host_kind.is_cone_like() && ctrl_kind.is_symmetric() {
        return BirthdayRole::SprayAsCone;
    }
    if host_kind.is_symmetric() && ctrl_kind.is_cone_like() {
        return BirthdayRole::ProbeAsSymmetric;
    }
    if host_kind == NatKind::Unknown && ctrl_kind.is_symmetric() {
        return BirthdayRole::SprayAsCone;
    }
    if host_kind.is_symmetric() && ctrl_kind == NatKind::Unknown {
        return BirthdayRole::ProbeAsSymmetric;
    }
    if round.is_multiple_of(2) {
        BirthdayRole::SprayAsCone
    } else {
        BirthdayRole::ProbeAsSymmetric
    }
}

pub(crate) async fn run(mut s: Session) {
    {
        let mut d = s.debug.lock().unwrap();
        d.enabled = true;
        d.state = "waiting_start".into();
        d.observed_addr = Some(canonical_addr(s.link.observed));
    }
    s.started.notified().await;
    let mut round = 0;
    let mut failures = 0;

    loop {
        round += 1;
        let hub = s.link.hub.clone();
        let reflectors = hub.reflectors();
        let port_mapped = hub.portmap.external_global();
        let nat = probe_nat(&hub.punch, s.link.observed, &reflectors, port_mapped).await;
        let last_nat_signature = Some((nat.kind, nat.observed_v4, nat.observed_v6));
        let ours = candidates(&hub.endpoint, &hub.relay, &nat, round).await;
        {
            let mut d = s.debug.lock().unwrap();
            d.state = "probing".into();
            d.round = round;
            d.failures = failures as u32;
            d.observed_addr = Some(canonical_addr(nat.primary_observed));
            d.nat_type = Some(nat.kind.label().to_string());
            d.port_mapped_addr = nat.port_mapped.map(canonical_addr);
            d.direct_method = None;
            d.prflx_discovered = 0;
            d.local_candidates = ours.iter().copied().map(canonical_addr).collect();
            d.direct_peer_addr = None;
            d.media_path = "relay".into();
        }
        debug!(
            session_id = s.session_id,
            round,
            nat = ?nat.kind,
            ?ours,
            "offering a direct path"
        );
        let offering = hub.offering();
        let offer = DirectOffer {
            round,
            addrs: ours.clone(),
            cert: hub.cert.fingerprint,
            nat: Some(nat.to_wire(true)),
        };
        match s.out.send(&HostMsg::Direct(offer)) {
            Ok(()) => {}
            Err(crate::host::SendError::Full) => {
                drop(offering);
                tokio::time::sleep(RETRY_AFTER_FAILURE[0]).await;
                continue;
            }
            Err(_) => return,
        }
        let established = establish(&mut s, round, &nat, &ours).await;
        drop(offering);
        let used = match established {
            Some((conn, first, method, _aux_endpoint)) => {
                let peer_str = canonical_addr(conn.remote_address());
                info!(
                    session_id = s.session_id,
                    peer = %conn.remote_address(),
                    method,
                    "direct path established"
                );
                {
                    let mut d = s.debug.lock().unwrap();
                    d.state = "established".into();
                    d.direct_peer_addr = Some(peer_str);
                    d.direct_method = Some(method.to_string());
                }
                serve(&mut s, conn, first).await
            }
            None => false,
        };
        if used {
            failures = 0;
            {
                let mut d = s.debug.lock().unwrap();
                d.failures = 0;
                d.direct_peer_addr = None;
                d.media_path = "relay".into();
                d.state = "retrying_after_loss".into();
            }
            tokio::time::sleep(RETRY_AFTER_LOSS).await;
            continue;
        }
        if let Some(wait) = RETRY_AFTER_FAILURE.get(failures) {
            failures += 1;
            {
                let mut d = s.debug.lock().unwrap();
                d.failures = failures as u32;
                d.state = "backoff".into();
            }
            debug!(session_id = s.session_id, round, "no direct path this round");
            tokio::time::sleep(*wait).await;
            continue;
        }

        info!(
            session_id = s.session_id,
            "no direct path after retries (symmetric NAT or firewall?), staying on relay and monitoring topology"
        );
        {
            let mut d = s.debug.lock().unwrap();
            d.state = "failed_relay_only".into();
            d.failures = failures as u32;
            d.direct_peer_addr = None;
            d.media_path = "relay".into();
        }

        let baseline_ips = snapshot_candidate_ips(&hub, &nat, round).await;
        let monitor_start = Instant::now();
        loop {
            tokio::select! {
                ans = s.answers.recv() => {
                    if ans.is_none() {
                        return;
                    }
                }
                () = tokio::time::sleep(TOPOLOGY_CHECK_EVERY) => {}
            }
            if s.answers.is_closed() {
                return;
            }
            let current_pm = hub.portmap.external_global();
            let current_nat =
                probe_nat(&hub.punch, s.link.observed, &hub.reflectors(), current_pm).await;
            let current_sig = (
                current_nat.kind,
                current_nat.observed_v4,
                current_nat.observed_v6,
            );
            let current_ips = snapshot_candidate_ips(&hub, &current_nat, round).await;
            let changed = last_nat_signature != Some(current_sig) || baseline_ips != current_ips;
            if changed || monitor_start.elapsed() >= TOPOLOGY_RETRY_AFTER {
                debug!(
                    session_id = s.session_id,
                    topology_changed = changed,
                    "re-attempting direct path after monitor wait"
                );
                failures = 0;
                break;
            }
        }
    }
}

async fn snapshot_candidate_ips(hub: &DirectHub, nat: &NatProfile, round: u32) -> HashSet<SocketAddr> {
    candidates(&hub.endpoint, &hub.relay, nat, round)
        .await
        .into_iter()
        .collect()
}

async fn establish(
    s: &mut Session,
    round: u32,
    host_nat: &NatProfile,
    ours: &[SocketAddr],
) -> Option<(Connection, RecvStream, &'static str, Option<Endpoint>)> {
    const MAX_PRFLX_TARGETS: usize = 32;
    let answer = tokio::time::timeout(ANSWER_TIMEOUT, async {
        loop {
            let a = s.answers.recv().await?;
            if a.round == round {
                return Some(a);
            }
        }
    })
    .await
    .ok()
    .flatten()?;

    let hub = s.link.hub.clone();
    let usable_addrs = usable(&answer.addrs, &hub.endpoint);
    let ordered = order_peer_candidates(&usable_addrs, ours);
    {
        let mut d = s.debug.lock().unwrap();
        d.peer_candidates = answer.addrs.iter().copied().map(canonical_addr).collect();
    }

    let ctrl_nat_info = answer.nat.as_ref();
    let ctrl_kind = NatKind::from_wire(ctrl_nat_info);
    let ctrl_disco = ctrl_nat_info.is_some_and(|n| (n.caps & DIRECT_CAP_DISCO) != 0);
    let both_birthday = ctrl_disco
        && ctrl_nat_info.is_some_and(|n| (n.caps & DIRECT_CAP_BIRTHDAY) != 0);
    let role = select_host_birthday_role(host_nat.kind, ctrl_kind, round, both_birthday);

    let (mut arrived, _expecting) = hub.expect(answer.cert);
    let token = derive_token(&hub.cert.fingerprint, &answer.cert, round);
    let (mut punch_rx, _punch_guard) = hub.punch.register(token);

    let mut punch_targets = ordered.clone();
    let mut seq_predicted: HashSet<SocketAddr> = HashSet::new();
    if let NatKind::SymmetricSeq(delta) = ctrl_kind
        && let Some(ctrl_pub) = ordered
            .iter()
            .copied()
            .find(|a| a.is_ipv4() && !is_local_or_private(a.ip()))
            .or_else(|| ordered.iter().copied().find(|a| a.is_ipv4()))
    {
        for port in sequential_ports(ctrl_pub.port(), Some(delta))
            .into_iter()
            .take(MAX_SEQ_TARGETS)
        {
            let cand = SocketAddr::new(ctrl_pub.ip(), port);
            if !punch_targets.contains(&cand) {
                seq_predicted.insert(cand);
                punch_targets.push(cand);
            }
        }
    }

    let ctrl_pub_v4 = ordered
        .iter()
        .copied()
        .find(|a| a.is_ipv4() && !is_local_or_private(a.ip()));

    let mut known_targets: HashSet<SocketAddr> = punch_targets.iter().copied().collect();
    let prflx_targets: Mutex<HashSet<SocketAddr>> = Mutex::new(HashSet::new());

    debug!(
        session_id = s.session_id,
        round,
        ?ordered,
        ?ctrl_kind,
        ?role,
        seq_count = seq_predicted.len(),
        "punching"
    );

    let spray_task = async {
        if role == BirthdayRole::SprayAsCone
            && let Some(ctrl_pub) = ctrl_pub_v4
        {
            let avoid: HashSet<u16> = ordered
                .iter()
                .filter(|a| a.ip() == ctrl_pub.ip())
                .map(|a| a.port())
                .collect();
            spray_ports(&hub.punch, ctrl_pub.ip(), token, &avoid).await;
        }
        std::future::pending::<()>().await;
    };

    let aux_probe_task = async {
        if role == BirthdayRole::ProbeAsSymmetric
            && let Some(ctrl_pub) = ctrl_pub_v4
        {
            return host_probe(
                &hub.punch,
                ctrl_pub,
                token,
                &hub.cert,
                answer.cert,
                CONNECT_TIMEOUT,
            )
            .await;
        }
        std::future::pending::<Option<(Connection, RecvStream, Endpoint)>>().await
    };

    let punch_driver = async {
        let mut iter = 0usize;
        let next_tick = tokio::time::sleep(Duration::ZERO);
        tokio::pin!(next_tick);
        loop {
            tokio::select! {
                () = &mut next_tick => {
                    for &addr in &punch_targets {
                        let pkt = PunchPacket::ping(token, rand::random());
                        hub.punch.send_punch(addr, &pkt);
                        if !ctrl_disco {
                            hub.punch.send_raw(addr, &LEGACY_PUNCH);
                        }
                    }
                    iter += 1;
                    let delay = if iter < FAST_PUNCHES {
                        FAST_PUNCH_EVERY
                    } else {
                        SLOW_PUNCH_EVERY
                    };
                    next_tick.as_mut().reset(Instant::now() + delay);
                }
                ev = punch_rx.recv() => {
                    let Some(ev) = ev else {
                        std::future::pending::<()>().await;
                        unreachable!()
                    };
                    if ev.pkt.token != token {
                        continue;
                    }
                    let from = canonical(ev.from);
                    if prflx_targets.lock().unwrap().len() < MAX_PRFLX_TARGETS
                        && known_targets.insert(from)
                    {
                        prflx_targets.lock().unwrap().insert(from);
                        punch_targets.insert(0, from);
                        let mut d = s.debug.lock().unwrap();
                        d.prflx_discovered = d.prflx_discovered.saturating_add(1);
                    }
                    match ev.pkt.kind {
                        PunchKind::Ping | PunchKind::AuxPing => {
                            let pong = PunchPacket::pong(token, ev.pkt.nonce, from);
                            hub.punch.send_punch(from, &pong);
                            let ping = PunchPacket::ping(token, rand::random());
                            hub.punch.send_punch(from, &ping);
                        }
                        PunchKind::Pong | PunchKind::Ready => {}
                    }
                }
            }
        }
    };

    tokio::pin!(spray_task);
    tokio::pin!(aux_probe_task);
    tokio::pin!(punch_driver);
    let mut aux_done = false;

    tokio::time::timeout(CONNECT_TIMEOUT, async {
        loop {
            tokio::select! {
                () = &mut spray_task => {}
                () = &mut punch_driver => {}
                aux = &mut aux_probe_task, if !aux_done => {
                    if let Some((conn, first, aux_ep)) = aux {
                        return Some((conn, first, "birthday_host", Some(aux_ep)));
                    }
                    aux_done = true;
                }
                c = chosen(&mut arrived) => {
                    let (conn, first) = c?;
                    let peer_addr = canonical(conn.remote_address());
                    let is_prflx = prflx_targets.lock().unwrap().contains(&peer_addr);
                    let method = if role == BirthdayRole::SprayAsCone && !ordered.contains(&peer_addr)
                    {
                        "birthday_ctrl"
                    } else if is_prflx {
                        "prflx_direct"
                    } else if seq_predicted.contains(&peer_addr) {
                        "sequential_port"
                    } else if host_nat.port_mapped.is_some()
                        && peer_addr.is_ipv4()
                        && !is_local_or_private(peer_addr.ip())
                    {
                        "port_mapped"
                    } else if super::is_global_unicast_ipv6(peer_addr.ip()) {
                        "ipv6_direct"
                    } else if is_same_lan(peer_addr, ours) {
                        "lan_direct"
                    } else {
                        "quic_direct"
                    };
                    return Some((conn, first, method, None));
                }
            }
        }
    })
    .await
    .ok()
    .flatten()
}

async fn chosen(arrived: &mut mpsc::Receiver<Connection>) -> Option<(Connection, RecvStream)> {
    let mut opened = JoinSet::new();
    let mut candidates = Vec::new();
    let res = loop {
        tokio::select! {
            Some(conn) = arrived.recv() => {
                candidates.push(conn.clone());
                opened.spawn(async move {
                    let first = conn.accept_uni().await;
                    (conn, first)
                });
            }
            Some(r) = opened.join_next(), if !opened.is_empty() => {
                if let Ok((conn, Ok(first))) = r {
                    break Some((conn, first));
                }
            }
            else => break None,
        }
    };
    let winner_id = res.as_ref().map(|(c, _)| c.stable_id());
    for c in candidates {
        if Some(c.stable_id()) != winner_id {
            c.close(0u32.into(), b"lost");
        }
    }
    while let Ok(c) = arrived.try_recv() {
        if Some(c.stable_id()) != winner_id {
            c.close(0u32.into(), b"lost");
        }
    }
    res
}

async fn serve(s: &mut Session, conn: Connection, first: RecvStream) -> bool {
    let mut tasks = JoinSet::new();
    tasks.spawn(accept_direct(
        conn.clone(),
        s.session_id,
        s.feed.clone(),
        Some(first),
    ));
    match open_lane(&conn, s.session_id, SessionLane::Control).await {
        Ok(send) => {
            tasks.spawn(s.paths.attach(conn.clone(), send));
        }
        Err(e) => {
            warn!(
                session_id = s.session_id,
                "can't open the direct lanes: {e:#}"
            );
            conn.close(0u32.into(), b"lanes");
            return false;
        }
    }
    let mut sel = Selector::default();
    let mut broken = s.paths.broken();
    let mut tick = tokio::time::interval(PROBE_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut sent_probes = std::collections::VecDeque::with_capacity(16);
    loop {
        let switch = tokio::select! {
            _ = tick.tick() => {
                let now = now_us();
                if sent_probes.len() == 16 {
                    sent_probes.pop_front();
                }
                sent_probes.push_back(now);
                let probe = HostDatagram::Probe { t: now };
                s.datagrams.send_on(Via::Relay, &probe);
                s.datagrams.send_on(Via::Direct, &probe);
                let sw = sel.decide(Instant::now());
                let mut d = s.debug.lock().unwrap();
                d.selector_relay_rtt_ms = sel.rtt(Via::Relay);
                d.selector_direct_rtt_ms = sel.rtt(Via::Direct);
                d.media_path = match sel.media() {
                    Via::Direct => "direct".into(),
                    Via::Relay => "relay".into(),
                };
                sw
            }
            e = s.echoes.recv() => {
                let Some((via, t)) = e else { break };
                let now = now_us();
                let Some(rtt_us) = now.checked_sub(t).filter(|&d| d <= 30_000_000) else {
                    continue;
                };
                if !sent_probes.contains(&t) {
                    continue;
                }
                let rtt = rtt_us as f64 / 1000.0;
                sel.sample(via, rtt, Instant::now());
                let mut d = s.debug.lock().unwrap();
                d.selector_relay_rtt_ms = sel.rtt(Via::Relay);
                d.selector_direct_rtt_ms = sel.rtt(Via::Direct);
                None
            }
            r = broken.changed() => {
                if r.is_err() {
                    break;
                }
                Some(sel.broken(Instant::now()))
            }
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {
                break;
            }
            e = conn.closed() => {
                info!(session_id = s.session_id, "direct path closed: {e}");
                break;
            }
        };
        if let Some(sw) = switch {
            info!(
                session_id = s.session_id,
                to = ?sw.to,
                lost = sw.lost,
                relay_ms = ?sel.rtt(Via::Relay),
                direct_ms = ?sel.rtt(Via::Direct),
                "video and audio switch paths"
            );
            apply(s, sw);
        }
    }
    if sel.media() == Via::Direct {
        apply(
            s,
            Switch {
                to: Via::Relay,
                lost: true,
            },
        );
    }
    s.paths.detach();
    conn.close(0u32.into(), b"closed");
    true
}

fn apply(s: &Session, sw: Switch) {
    s.paths.set_media(sw.to);
    if let Some(acks) = s.acks.get() {
        acks.path_changed(sw.lost);
    }
    if sw.lost
        && let Some(tx) = s.keyframe.upgrade()
    {
        let _ = tx.try_send(Request::Keyframe(None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::quic_pair;

    #[tokio::test]
    async fn the_host_uses_the_connection_the_controller_chose() {
        let (_ignored, first) = quic_pair().await;
        let (picked, second) = quic_pair().await;
        let want = second.stable_id();
        let (tx, mut arrived) = mpsc::channel(1);
        tokio::spawn(async move {
            tx.send(first).await.unwrap();
            tx.send(second).await.unwrap();
        });
        let controller = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let mut lane = picked.open_uni().await.unwrap();
            lane.write_all(b"lane").await.unwrap();
            lane
        };
        let (got, _lane) = tokio::join!(
            tokio::time::timeout(Duration::from_secs(5), chosen(&mut arrived)),
            controller
        );
        let (conn, mut stream) = got.unwrap().unwrap();
        assert_eq!(conn.stable_id(), want);
        let mut b = [0u8; 4];
        stream.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"lane");
    }

    #[tokio::test]
    async fn no_connection_no_choice() {
        let (tx, mut arrived) = mpsc::channel::<Connection>(1);
        drop(tx);
        assert!(chosen(&mut arrived).await.is_none());
    }
}
