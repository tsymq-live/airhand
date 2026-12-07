use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_proto::SessionLane;
use airhand_proto::session::{DIRECT_CAP_BIRTHDAY, DIRECT_CAP_DISCO, DirectOffer};
use anyhow::Result;
use quinn::{Connection, Endpoint};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use super::birthday::{controller_probe, spray_ports};
use super::nat::{NatKind, NatProfile, probe_nat};
use super::portmap::PortMapper;
use super::punch::{
    LEGACY_PUNCH, PunchKind, PunchPacket, derive_token, sequential_ports,
};
use super::tls::{Cert, SERVER_NAME, client_config};
use super::{
    Paths, Punch, candidates, canonical, is_global_unicast_ipv6, is_local_or_private, is_same_lan,
    order_peer_candidates, usable,
};
use crate::debug::{ControllerDirectState, canonical_addr};
use crate::lanes::{Feed, accept_direct, open_lane};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(9);
const WAN_CONNECT_GRACE: Duration = Duration::from_millis(180);
const AUX_PING_FALLBACK_DELAY: Duration = Duration::from_millis(150);
const FAST_PUNCH_EVERY: Duration = Duration::from_millis(80);
const FAST_PUNCHES: usize = 8;
const SLOW_PUNCH_EVERY: Duration = Duration::from_millis(250);
const MAX_SEQ_TARGETS: usize = 16;

pub(crate) struct Session {
    pub endpoint: Endpoint,
    pub punch: Punch,
    pub reflectors: Arc<Mutex<Vec<SocketAddr>>>,
    pub portmap: Arc<PortMapper>,
    pub session_id: u64,
    pub observed: SocketAddr,
    pub paths: Paths,
    pub feed: Feed,
    pub offers: mpsc::Receiver<DirectOffer>,
    pub answer: Box<dyn Fn(DirectOffer) + Send + Sync>,
    pub debug: Arc<Mutex<ControllerDirectState>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BirthdayRole {
    None,
    SprayAsCone,
    ProbeAsSymmetric,
}

const OFFER_COOLDOWN: Duration = Duration::from_secs(1);
const MAX_PRFLX_TARGETS: usize = 32;
const MAX_DIALS: usize = 64;

fn select_ctrl_birthday_role(
    ctrl_kind: NatKind,
    host_kind: NatKind,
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
        return BirthdayRole::ProbeAsSymmetric;
    }
    if host_kind.is_symmetric() && ctrl_kind.is_cone_like() {
        return BirthdayRole::SprayAsCone;
    }
    if host_kind == NatKind::Unknown && ctrl_kind.is_symmetric() {
        return BirthdayRole::ProbeAsSymmetric;
    }
    if host_kind.is_symmetric() && ctrl_kind == NatKind::Unknown {
        return BirthdayRole::SprayAsCone;
    }
    if round.is_multiple_of(2) {
        BirthdayRole::ProbeAsSymmetric
    } else {
        BirthdayRole::SprayAsCone
    }
}

pub(crate) async fn run(s: Session) {
    let Session {
        endpoint,
        punch,
        reflectors,
        portmap,
        session_id,
        observed,
        paths,
        feed,
        mut offers,
        answer,
        debug,
    } = s;
    {
        debug.lock().unwrap().observed_addr = Some(canonical_addr(observed));
    }
    let cert = match Cert::generate() {
        Ok(c) => c,
        Err(e) => {
            warn!(session_id, "direct paths are unavailable: {e:#}");
            return;
        }
    };
    let mut next: Option<DirectOffer> = None;
    let mut last_round = 0u32;
    let mut last_offer_at: Option<Instant> = None;
    loop {
        let offer = match next.take() {
            Some(o) => o,
            None => match offers.recv().await {
                Some(o) => o,
                None => return,
            },
        };
        if offer.round <= last_round {
            continue;
        }
        if let Some(prev) = last_offer_at {
            let elapsed = prev.elapsed();
            if elapsed < OFFER_COOLDOWN {
                tokio::time::sleep(OFFER_COOLDOWN - elapsed).await;
            }
        }
        last_round = offer.round;
        last_offer_at = Some(Instant::now());

        let refl_snapshot = reflectors.lock().unwrap().clone();
        let port_mapped = portmap.external_global();
        let nat = probe_nat(&punch, observed, &refl_snapshot, port_mapped).await;
        let ours = candidates(&endpoint, paths.relay(), &nat, offer.round).await;

        {
            let mut d = debug.lock().unwrap();
            d.observed_addr = Some(canonical_addr(nat.primary_observed));
            d.nat_type = Some(nat.kind.label().to_string());
            d.port_mapped_addr = nat.port_mapped.map(canonical_addr);
            d.direct_method = None;
            d.prflx_discovered = 0;
            d.local_candidates = ours.iter().copied().map(canonical_addr).collect();
            d.peer_candidates = offer.addrs.iter().copied().map(canonical_addr).collect();
            d.direct_peer_addr = None;
        }

        let token = derive_token(&offer.cert, &cert.fingerprint, offer.round);
        let (punch_rx, _punch_guard) = punch.register(token);

        debug!(
            session_id,
            round = offer.round,
            nat = ?nat.kind,
            ?ours,
            theirs = ?offer.addrs,
            "the host offers a direct path"
        );
        answer(DirectOffer {
            round: offer.round,
            addrs: ours.clone(),
            cert: cert.fingerprint,
            nat: Some(nat.to_wire(true)),
        });

        let conn_res = tokio::select! {
            c = connect_round(
                &endpoint,
                &punch,
                &cert,
                &offer,
                &nat,
                &ours,
                token,
                punch_rx,
                &debug,
            ) => c,
            o = recv_newer_offer(&mut offers, last_round) => {
                next = o;
                if next.is_none() { return; }
                continue;
            }
        };
        let (conn, method, aux_endpoint) = match conn_res {
            Ok(v) => v,
            Err(e) => {
                debug!(session_id, "no direct path this round: {e:#}");
                continue;
            }
        };
        let _aux_ep = aux_endpoint;
        let send = match open_lane(&conn, session_id, SessionLane::Control).await {
            Ok(s) => s,
            Err(e) => {
                debug!(session_id, "can't open the direct lanes: {e:#}");
                conn.close(0u32.into(), b"lanes");
                continue;
            }
        };
        let peer_addr = canonical_addr(conn.remote_address());
        {
            let mut d = debug.lock().unwrap();
            d.direct_peer_addr = Some(peer_addr);
            d.direct_method = Some(method.to_string());
        }
        info!(session_id, peer = %conn.remote_address(), method, "direct path established");
        let mut tasks = JoinSet::new();
        tasks.spawn(accept_direct(conn.clone(), session_id, feed.clone(), None));
        tasks.spawn(paths.attach(conn.clone(), send));
        tokio::select! {
            e = conn.closed() => info!(session_id, "direct path closed: {e}"),
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {
                info!(session_id, "direct path task exited");
            }
            o = recv_newer_offer(&mut offers, last_round) => next = o,
        }
        paths.detach();
        {
            let mut d = debug.lock().unwrap();
            d.direct_peer_addr = None;
            d.direct_method = None;
        }
        drop(tasks);
        conn.close(0u32.into(), b"closed");
        drop(_aux_ep);
        if next.is_none() && offers.is_closed() {
            return;
        }
    }
}

async fn recv_newer_offer(offers: &mut mpsc::Receiver<DirectOffer>, min_round: u32) -> Option<DirectOffer> {
    loop {
        let o = offers.recv().await?;
        if o.round > min_round {
            return Some(o);
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn connect_round(
    endpoint: &Endpoint,
    punch: &Punch,
    cert: &Cert,
    offer: &DirectOffer,
    ctrl_nat: &NatProfile,
    ours: &[SocketAddr],
    token: [u8; 16],
    mut punch_rx: mpsc::Receiver<super::socket::PunchEvent>,
    debug: &Arc<Mutex<ControllerDirectState>>,
) -> Result<(Connection, &'static str, Option<Endpoint>)> {
    let config = client_config(cert, offer.cert)?;
    let usable_addrs = usable(&offer.addrs, endpoint);
    let ordered = order_peer_candidates(&usable_addrs, ours);

    let host_nat_info = offer.nat.as_ref();
    let host_kind = NatKind::from_wire(host_nat_info);
    let host_disco = host_nat_info.is_some_and(|n| (n.caps & DIRECT_CAP_DISCO) != 0);
    let both_birthday =
        host_disco && host_nat_info.is_some_and(|n| (n.caps & DIRECT_CAP_BIRTHDAY) != 0);
    let role = select_ctrl_birthday_role(ctrl_nat.kind, host_kind, offer.round, both_birthday);

    let mut punch_targets = ordered.clone();
    let mut seq_predicted: HashSet<SocketAddr> = HashSet::new();
    if let NatKind::SymmetricSeq(delta) = host_kind
        && let Some(host_pub) = ordered
            .iter()
            .copied()
            .find(|a| a.is_ipv4() && !is_local_or_private(a.ip()))
            .or_else(|| ordered.iter().copied().find(|a| a.is_ipv4()))
    {
        for port in sequential_ports(host_pub.port(), Some(delta))
            .into_iter()
            .take(MAX_SEQ_TARGETS)
        {
            let cand = SocketAddr::new(host_pub.ip(), port);
            if !punch_targets.contains(&cand) {
                seq_predicted.insert(cand);
                punch_targets.push(cand);
            }
        }
    }

    let host_pub_v4 = ordered
        .iter()
        .copied()
        .find(|a| a.is_ipv4() && !is_local_or_private(a.ip()));

    let mut known_targets: HashSet<SocketAddr> = punch_targets.iter().copied().collect();
    let mut prflx_targets: HashSet<SocketAddr> = HashSet::new();
    let mut dialed: HashSet<SocketAddr> = HashSet::new();
    let mut aux_scheduled: HashSet<SocketAddr> = HashSet::new();
    let mut attempts: JoinSet<Result<Connection>> = JoinSet::new();
    let mut aux_fallbacks: JoinSet<SocketAddr> = JoinSet::new();

    for &addr in ordered.iter().filter(|a| is_same_lan(**a, ours)) {
        spawn_dial(endpoint, &config, addr, &mut attempts, &mut dialed);
    }

    let spray_task = async {
        if role == BirthdayRole::SprayAsCone
            && let Some(host_pub) = host_pub_v4
        {
            let avoid: HashSet<u16> = ordered
                .iter()
                .filter(|a| a.ip() == host_pub.ip())
                .map(|a| a.port())
                .collect();
            spray_ports(punch, host_pub.ip(), token, &avoid).await;
        }
        std::future::pending::<()>().await;
    };

    let aux_probe_task = async {
        if role == BirthdayRole::ProbeAsSymmetric
            && let Some(host_pub) = host_pub_v4
        {
            return controller_probe(
                punch,
                host_pub,
                token,
                cert,
                offer.cert,
                CONNECT_TIMEOUT,
            )
            .await;
        }
        std::future::pending::<Option<(Connection, Endpoint)>>().await
    };

    tokio::pin!(spray_task);
    tokio::pin!(aux_probe_task);

    let wan_grace = tokio::time::sleep(WAN_CONNECT_GRACE);
    tokio::pin!(wan_grace);
    let mut wan_done = false;

    let next_punch = tokio::time::sleep(Duration::ZERO);
    tokio::pin!(next_punch);
    let mut punch_iter = 0usize;
    let mut aux_done = false;

    let outcome = tokio::time::timeout(CONNECT_TIMEOUT, async {
        loop {
            tokio::select! {
                () = &mut spray_task => {}
                aux = &mut aux_probe_task, if !aux_done => {
                    if let Some((conn, aux_ep)) = aux {
                        return Ok((conn, "birthday_ctrl", Some(aux_ep)));
                    }
                    aux_done = true;
                }
                () = &mut wan_grace, if !wan_done => {
                    wan_done = true;
                    for &addr in &punch_targets {
                        spawn_dial(endpoint, &config, addr, &mut attempts, &mut dialed);
                    }
                }
                () = &mut next_punch => {
                    for &addr in &punch_targets {
                        let pkt = PunchPacket::ping(token, rand::random());
                        punch.send_punch(addr, &pkt);
                        if !host_disco {
                            punch.send_raw(addr, &LEGACY_PUNCH);
                        }
                    }
                    punch_iter += 1;
                    let delay = if punch_iter < FAST_PUNCHES {
                        FAST_PUNCH_EVERY
                    } else {
                        SLOW_PUNCH_EVERY
                    };
                    next_punch.as_mut().reset(Instant::now() + delay);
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
                    if prflx_targets.len() < MAX_PRFLX_TARGETS && known_targets.insert(from) {
                        prflx_targets.insert(from);
                        punch_targets.insert(0, from);
                        let mut d = debug.lock().unwrap();
                        d.prflx_discovered = d.prflx_discovered.saturating_add(1);
                    }
                    match ev.pkt.kind {
                        PunchKind::Ping => {
                            let pong = PunchPacket::pong(token, ev.pkt.nonce, from);
                            punch.send_punch(from, &pong);
                            spawn_dial(endpoint, &config, from, &mut attempts, &mut dialed);
                        }
                        PunchKind::Pong | PunchKind::Ready => {
                            spawn_dial(endpoint, &config, from, &mut attempts, &mut dialed);
                        }
                        PunchKind::AuxPing => {
                            let pong = PunchPacket::pong(token, ev.pkt.nonce, from);
                            punch.send_punch(from, &pong);
                            if !dialed.contains(&from)
                                && aux_scheduled.len() < MAX_DIALS
                                && aux_scheduled.insert(from)
                            {
                                aux_fallbacks.spawn(async move {
                                    tokio::time::sleep(AUX_PING_FALLBACK_DELAY).await;
                                    from
                                });
                            }
                        }
                    }
                }
                Some(res) = aux_fallbacks.join_next(), if !aux_fallbacks.is_empty() => {
                    if let Ok(addr) = res {
                        spawn_dial(endpoint, &config, addr, &mut attempts, &mut dialed);
                    }
                }
                Some(done) = attempts.join_next(), if !attempts.is_empty() => {
                    if let Ok(Ok(conn)) = done {
                        let peer_addr = canonical(conn.remote_address());
                        let method = if role == BirthdayRole::SprayAsCone
                            && (prflx_targets.contains(&peer_addr) || !ordered.contains(&peer_addr))
                        {
                            "birthday_host"
                        } else if prflx_targets.contains(&peer_addr) {
                            "prflx_direct"
                        } else if seq_predicted.contains(&peer_addr) {
                            "sequential_port"
                        } else if ctrl_nat.port_mapped.is_some()
                            && peer_addr.is_ipv4()
                            && !is_local_or_private(peer_addr.ip())
                        {
                            "port_mapped"
                        } else if is_global_unicast_ipv6(peer_addr.ip()) {
                            "ipv6_direct"
                        } else if is_same_lan(peer_addr, ours) {
                            "lan_direct"
                        } else {
                            "quic_direct"
                        };
                        return Ok((conn, method, None));
                    }
                }
            }
        }
    })
    .await;

    while let Some(res) = attempts.try_join_next() {
        if let Ok(Ok(extra)) = res {
            extra.close(0u32.into(), b"lost");
        }
    }

    match outcome {
        Ok(res) => res,
        Err(_) => Err(anyhow::anyhow!("timed out connecting the direct path")),
    }
}

fn spawn_dial(
    endpoint: &Endpoint,
    config: &quinn::ClientConfig,
    addr: SocketAddr,
    attempts: &mut JoinSet<Result<Connection>>,
    dialed: &mut HashSet<SocketAddr>,
) {
    let addr = canonical(addr);
    if dialed.len() >= MAX_DIALS || !dialed.insert(addr) {
        return;
    }
    match endpoint.connect_with(config.clone(), addr, SERVER_NAME) {
        Ok(connecting) => {
            attempts.spawn(async move { Ok(connecting.await?) });
        }
        Err(e) => {
            debug!(%addr, "skipping unusable direct candidate: {e:#}");
        }
    }
}
