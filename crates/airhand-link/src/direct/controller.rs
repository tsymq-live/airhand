use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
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
    Paths, Punch, candidates, canonical, is_global_unicast_ipv6, is_local_or_private,
    is_routable_public_ipv4, is_same_lan, merge_candidates, order_peer_candidates, usable,
};
use crate::bypass;
use crate::debug::{ControllerDirectState, canonical_addr};
use crate::lanes::{Feed, Via, accept_direct_via, open_lane};
use crate::net::DirectTransport;
use crate::paths::PathKind;
use crate::tasks::OwnedTask;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(9);
const WAN_CONNECT_GRACE: Duration = Duration::from_millis(180);
const CONNECT_RACE_GRACE: Duration = Duration::from_millis(400);
const AUX_PING_FALLBACK_DELAY: Duration = Duration::from_millis(150);
const FAST_PUNCH_EVERY: Duration = Duration::from_millis(80);
const FAST_PUNCHES: usize = 8;
const SLOW_PUNCH_EVERY: Duration = Duration::from_millis(250);
const MAX_SEQ_TARGETS: usize = 16;
const SECONDARY_ATTACH_DELAY: Duration = Duration::from_millis(80);

pub(crate) struct Session {
    pub endpoint: Endpoint,
    pub punch: Punch,
    pub primary_kind: PathKind,
    pub alt: Option<DirectTransport>,
    pub reflectors: Arc<Mutex<Vec<SocketAddr>>>,
    pub bypass_reflectors: Arc<Mutex<Vec<SocketAddr>>>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum DialSlot {
    Primary,
    Alt,
}

struct DialWin {
    kind: PathKind,
    conn: Connection,
    method: &'static str,
    aux_ep: Option<Endpoint>,
}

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

fn reflectors_for(
    kind: PathKind,
    reflectors: &Arc<Mutex<Vec<SocketAddr>>>,
    bypass_reflectors: &Arc<Mutex<Vec<SocketAddr>>>,
) -> Vec<SocketAddr> {
    match kind {
        PathKind::System => reflectors.lock().unwrap().clone(),
        PathKind::PhysicalBypass => {
            let by = bypass_reflectors.lock().unwrap().clone();
            if !by.is_empty() {
                return by;
            }
            reflectors
                .lock()
                .unwrap()
                .iter()
                .copied()
                .filter(|a| !bypass::is_fake_or_tun_ip(a.ip()))
                .collect()
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn gather_ctrl_nat_and_candidates(
    endpoint: &Endpoint,
    punch: &Punch,
    primary_kind: PathKind,
    alt: Option<&DirectTransport>,
    relay: &Connection,
    reflectors: &Arc<Mutex<Vec<SocketAddr>>>,
    bypass_reflectors: &Arc<Mutex<Vec<SocketAddr>>>,
    portmap: &Arc<PortMapper>,
    observed: SocketAddr,
    round: u32,
) -> (NatProfile, Option<NatProfile>, Vec<SocketAddr>) {
    let port_mapped = portmap.external_global();
    let primary_pm = (alt.is_none() || primary_kind == PathKind::PhysicalBypass)
        .then_some(port_mapped)
        .flatten();
    let alt_pm = alt
        .filter(|a| a.kind == PathKind::PhysicalBypass)
        .and(port_mapped);

    let refl_primary = reflectors_for(primary_kind, reflectors, bypass_reflectors);
    let primary_fut = async {
        let nat = probe_nat(punch, observed, &refl_primary, primary_pm).await;
        let cands = candidates(endpoint, relay, &nat, round, punch.uplink()).await;
        (nat, cands)
    };

    if let Some(alt_tr) = alt {
        let refl_alt = reflectors_for(alt_tr.kind, reflectors, bypass_reflectors);
        let alt_fut = async {
            let nat = probe_nat(&alt_tr.punch, observed, &refl_alt, alt_pm).await;
            let cands =
                candidates(&alt_tr.endpoint, relay, &nat, round, alt_tr.punch.uplink()).await;
            (nat, cands)
        };
        let ((p_nat, p_cands), (a_nat, a_cands)) = tokio::join!(primary_fut, alt_fut);
        let merged = merge_candidates(p_cands, a_cands);
        (p_nat, Some(a_nat), merged)
    } else {
        let (p_nat, p_cands) = primary_fut.await;
        (p_nat, None, p_cands)
    }
}

pub(crate) async fn run(s: Session) {
    let Session {
        endpoint,
        punch,
        primary_kind,
        alt,
        reflectors,
        bypass_reflectors,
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

        let (primary_nat, alt_nat, ours) = gather_ctrl_nat_and_candidates(
            &endpoint,
            &punch,
            primary_kind,
            alt.as_ref(),
            paths.relay(),
            &reflectors,
            &bypass_reflectors,
            &portmap,
            observed,
            offer.round,
        )
        .await;

        let effective_nat = if primary_nat.kind != NatKind::Unknown {
            &primary_nat
        } else if let Some(ref an) = alt_nat {
            an
        } else {
            &primary_nat
        };
        let display_observed = if !bypass::is_fake_or_tun_ip(primary_nat.primary_observed.ip()) {
            primary_nat.primary_observed
        } else if let Some(ref an) = alt_nat {
            an.primary_observed
        } else {
            primary_nat.primary_observed
        };

        {
            let mut d = debug.lock().unwrap();
            d.observed_addr = Some(canonical_addr(display_observed));
            d.nat_type = Some(effective_nat.kind.label().to_string());
            d.port_mapped_addr = primary_nat
                .port_mapped
                .or_else(|| alt_nat.as_ref().and_then(|a| a.port_mapped))
                .map(canonical_addr);
            d.direct_method = None;
            d.prflx_discovered = 0;
            d.local_candidates = ours.iter().copied().map(canonical_addr).collect();
            d.peer_candidates = offer.addrs.iter().copied().map(canonical_addr).collect();
            d.direct_peer_addr = None;
            d.active_direct_kind = None;
            d.alt_direct_peer_addr = None;
            d.alt_direct_kind = None;
        }

        let token = derive_token(&offer.cert, &cert.fingerprint, offer.round);
        let (punch_rx, _punch_guard) = punch.register(token);
        let (alt_punch_rx, _alt_punch_guard) = match alt.as_ref() {
            Some(a) => {
                let (rx, guard) = a.punch.register(token);
                (Some(rx), Some(guard))
            }
            None => (None, None),
        };

        debug!(
            session_id,
            round = offer.round,
            nat = ?effective_nat.kind,
            ?ours,
            theirs = ?offer.addrs,
            "the host offers a direct path"
        );
        answer(DirectOffer {
            round: offer.round,
            addrs: ours.clone(),
            cert: cert.fingerprint,
            nat: Some(effective_nat.to_wire(true)),
        });

        let conn_res = tokio::select! {
            c = connect_round(
                &endpoint,
                &punch,
                primary_kind,
                alt.as_ref(),
                &cert,
                &offer,
                effective_nat,
                &ours,
                token,
                punch_rx,
                alt_punch_rx,
                &debug,
            ) => c,
            o = recv_newer_offer(&mut offers, last_round) => {
                next = o;
                if next.is_none() { return; }
                continue;
            }
        };
        let (mut primary, mut secondary) = match conn_res {
            Ok(v) => v,
            Err(e) => {
                debug!(session_id, "no direct path this round: {e:#}");
                continue;
            }
        };

        let send = match open_lane(&primary.conn, session_id, SessionLane::Control).await {
            Ok(s) => s,
            Err(e) => {
                debug!(session_id, "can't open the direct lanes on primary: {e:#}");
                primary.conn.close(0u32.into(), b"lanes");
                drop(primary.aux_ep.take());
                if let Some(mut sec) = secondary.take() {
                    match open_lane(&sec.conn, session_id, SessionLane::Control).await {
                        Ok(s2) => {
                            primary = sec;
                            s2
                        }
                        Err(e2) => {
                            debug!(session_id, "can't open direct lanes on fallback secondary: {e2:#}");
                            sec.conn.close(0u32.into(), b"lanes");
                            drop(sec.aux_ep.take());
                            continue;
                        }
                    }
                } else {
                    continue;
                }
            }
        };

        let peer_addr = canonical_addr(primary.conn.remote_address());
        {
            let mut d = debug.lock().unwrap();
            d.direct_peer_addr = Some(peer_addr);
            d.direct_method = Some(primary.method.to_string());
            d.active_direct_kind = Some(primary.kind.label().to_string());
        }
        info!(
            session_id,
            peer = %primary.conn.remote_address(),
            kind = primary.kind.label(),
            method = primary.method,
            "direct path established"
        );

        let mut primary_tasks: Vec<OwnedTask<()>> = Vec::new();
        primary_tasks.push(OwnedTask(tokio::spawn(accept_direct_via(
            primary.conn.clone(),
            session_id,
            feed.clone(),
            None,
            Via::Direct,
        ))));
        primary_tasks.push(OwnedTask(tokio::spawn(paths.attach_slot(
            Via::Direct,
            primary.conn.clone(),
            send,
            primary.kind,
        ))));
        let mut primary_slot = Some(primary);

        let mut secondary_tasks: Vec<OwnedTask<()>> = Vec::new();
        let mut secondary_slot: Option<DialWin> = None;
        if let Some(mut sec) = secondary.take() {
            let mut aborted = false;
            tokio::select! {
                () = tokio::time::sleep(SECONDARY_ATTACH_DELAY) => {}
                e = async {
                    match primary_slot.as_ref() {
                        Some(p) => p.conn.closed().await,
                        None => std::future::pending().await,
                    }
                } => {
                    info!(session_id, "primary direct path closed before secondary attach: {e}");
                    paths.detach_slot(Via::Direct);
                    primary_tasks.clear();
                    if let Some(mut p) = primary_slot.take() {
                        p.conn.close(0u32.into(), b"closed");
                        drop(p.aux_ep.take());
                    }
                    let mut d = debug.lock().unwrap();
                    d.direct_peer_addr = None;
                    d.direct_method = None;
                    d.active_direct_kind = None;
                }
                o = recv_newer_offer(&mut offers, last_round) => {
                    next = o;
                    aborted = true;
                }
            }
            if aborted {
                sec.conn.close(0u32.into(), b"closed");
                drop(sec.aux_ep.take());
                paths.detach();
                {
                    let mut d = debug.lock().unwrap();
                    d.direct_peer_addr = None;
                    d.direct_method = None;
                    d.active_direct_kind = None;
                    d.alt_direct_peer_addr = None;
                    d.alt_direct_kind = None;
                }
                primary_tasks.clear();
                if let Some(mut p) = primary_slot.take() {
                    p.conn.close(0u32.into(), b"closed");
                    drop(p.aux_ep.take());
                }
                if next.is_none() && offers.is_closed() {
                    return;
                }
                continue;
            }
            match open_lane(&sec.conn, session_id, SessionLane::Control).await {
                Ok(sec_send) => {
                    info!(
                        session_id,
                        peer = %sec.conn.remote_address(),
                        kind = sec.kind.label(),
                        method = sec.method,
                        "secondary direct path attached (hot standby)"
                    );
                    secondary_tasks.push(OwnedTask(tokio::spawn(accept_direct_via(
                        sec.conn.clone(),
                        session_id,
                        feed.clone(),
                        None,
                        Via::DirectAlt,
                    ))));
                    secondary_tasks.push(OwnedTask(tokio::spawn(paths.attach_slot(
                        Via::DirectAlt,
                        sec.conn.clone(),
                        sec_send,
                        sec.kind,
                    ))));
                    {
                        let mut d = debug.lock().unwrap();
                        d.alt_direct_peer_addr = Some(canonical_addr(sec.conn.remote_address()));
                        d.alt_direct_kind = Some(sec.kind.label().to_string());
                    }
                    secondary_slot = Some(sec);
                }
                Err(e) => {
                    debug!(session_id, "secondary direct lane open failed: {e:#}");
                    sec.conn.close(0u32.into(), b"lanes");
                    drop(sec.aux_ep.take());
                }
            }
        }

        while primary_slot.is_some() || secondary_slot.is_some() {
            tokio::select! {
                e = async {
                    match primary_slot.as_ref() {
                        Some(p) => p.conn.closed().await,
                        None => std::future::pending().await,
                    }
                } => {
                    info!(session_id, "primary direct path closed: {e}");
                    paths.detach_slot(Via::Direct);
                    primary_tasks.clear();
                    if let Some(mut p) = primary_slot.take() {
                        p.conn.close(0u32.into(), b"closed");
                        drop(p.aux_ep.take());
                    }
                    let mut d = debug.lock().unwrap();
                    d.direct_peer_addr = None;
                    d.direct_method = None;
                    d.active_direct_kind = paths.active_direct_kind().map(|k| k.label().to_string());
                }
                e = async {
                    match secondary_slot.as_ref() {
                        Some(s2) => s2.conn.closed().await,
                        None => std::future::pending().await,
                    }
                } => {
                    info!(session_id, "secondary direct path closed: {e}");
                    paths.detach_slot(Via::DirectAlt);
                    secondary_tasks.clear();
                    if let Some(mut s2) = secondary_slot.take() {
                        s2.conn.close(0u32.into(), b"closed");
                        drop(s2.aux_ep.take());
                    }
                    let mut d = debug.lock().unwrap();
                    d.alt_direct_peer_addr = None;
                    d.alt_direct_kind = None;
                    d.active_direct_kind = paths.active_direct_kind().map(|k| k.label().to_string());
                }
                o = recv_newer_offer(&mut offers, last_round) => {
                    next = o;
                    break;
                }
            }
        }

        paths.detach();
        {
            let mut d = debug.lock().unwrap();
            d.direct_peer_addr = None;
            d.direct_method = None;
            d.active_direct_kind = None;
            d.alt_direct_peer_addr = None;
            d.alt_direct_kind = None;
        }
        primary_tasks.clear();
        secondary_tasks.clear();
        if let Some(mut p) = primary_slot.take() {
            p.conn.close(0u32.into(), b"closed");
            drop(p.aux_ep.take());
        }
        if let Some(mut s2) = secondary_slot.take() {
            s2.conn.close(0u32.into(), b"closed");
            drop(s2.aux_ep.take());
        }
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

fn score_winner(win: &DialWin, ours: &[SocketAddr]) -> f64 {
    let rtt_ms = (win.conn.rtt().as_secs_f64() * 1000.0).max(0.1);
    let mut bonus = 0.0;
    if is_same_lan(canonical(win.conn.remote_address()), ours) {
        bonus += 30.0;
    }
    if win.kind == PathKind::PhysicalBypass {
        bonus += 15.0;
    }
    rtt_ms - bonus
}

fn is_path_diverse(a: &DialWin, b: &DialWin) -> bool {
    a.kind != b.kind
        || canonical(a.conn.remote_address()).ip() != canonical(b.conn.remote_address()).ip()
}

fn diversity_satisfied(winners: &[DialWin], has_alt: bool) -> bool {
    if has_alt {
        let has_sys = winners.iter().any(|w| w.kind == PathKind::System);
        let has_bypass = winners.iter().any(|w| w.kind == PathKind::PhysicalBypass);
        has_sys && has_bypass
    } else {
        let distinct_ips: HashSet<IpAddr> = winners
            .iter()
            .map(|w| canonical(w.conn.remote_address()).ip())
            .collect();
        distinct_ips.len() >= 2
    }
}

fn classify_method(
    peer_addr: SocketAddr,
    role: BirthdayRole,
    prflx_targets: &HashSet<SocketAddr>,
    ordered: &[SocketAddr],
    seq_predicted: &HashSet<SocketAddr>,
    ctrl_nat: &NatProfile,
    ours: &[SocketAddr],
) -> &'static str {
    if role == BirthdayRole::SprayAsCone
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
    }
}

#[allow(clippy::too_many_arguments)]
async fn connect_round(
    endpoint: &Endpoint,
    punch: &Punch,
    primary_kind: PathKind,
    alt: Option<&DirectTransport>,
    cert: &Cert,
    offer: &DirectOffer,
    ctrl_nat: &NatProfile,
    ours: &[SocketAddr],
    token: [u8; 16],
    mut punch_rx: mpsc::Receiver<super::socket::PunchEvent>,
    mut alt_punch_rx: Option<mpsc::Receiver<super::socket::PunchEvent>>,
    debug: &Arc<Mutex<ControllerDirectState>>,
) -> Result<(DialWin, Option<DialWin>)> {
    let config = client_config(cert, offer.cert)?;

    let mut usable_addrs = usable(&offer.addrs, endpoint);
    if let Some(alt_tr) = alt {
        for addr in usable(&offer.addrs, &alt_tr.endpoint) {
            if !usable_addrs.contains(&addr) {
                usable_addrs.push(addr);
            }
        }
    }
    let ordered = order_peer_candidates(&usable_addrs, ours);

    let distinct_public_ips: HashSet<IpAddr> = usable_addrs
        .iter()
        .map(|a| canonical(*a).ip())
        .filter(|ip| match ip {
            IpAddr::V4(v4) => is_routable_public_ipv4(*v4),
            IpAddr::V6(_) => is_global_unicast_ipv6(*ip),
        })
        .collect();
    let has_alt = alt.is_some();
    let should_race = has_alt || distinct_public_ips.len() >= 2;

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
    let mut dialed: HashSet<(DialSlot, SocketAddr)> = HashSet::new();
    let mut aux_scheduled: HashSet<(DialSlot, SocketAddr)> = HashSet::new();
    let mut attempts: JoinSet<Result<(PathKind, Connection)>> = JoinSet::new();
    let mut aux_fallbacks: JoinSet<(DialSlot, SocketAddr)> = JoinSet::new();

    for &addr in ordered.iter().filter(|a| is_same_lan(**a, ours)) {
        spawn_dial(
            endpoint,
            primary_kind,
            DialSlot::Primary,
            &config,
            addr,
            &mut attempts,
            &mut dialed,
        );
        if let Some(alt_tr) = alt {
            spawn_dial(
                &alt_tr.endpoint,
                alt_tr.kind,
                DialSlot::Alt,
                &config,
                addr,
                &mut attempts,
                &mut dialed,
            );
        }
    }

    let (birthday_punch, birthday_kind) = alt
        .filter(|a| a.kind == PathKind::PhysicalBypass)
        .map(|a| (&a.punch, a.kind))
        .unwrap_or((punch, primary_kind));

    let spray_task = async {
        if role == BirthdayRole::SprayAsCone
            && let Some(host_pub) = host_pub_v4
        {
            let avoid: HashSet<u16> = ordered
                .iter()
                .filter(|a| a.ip() == host_pub.ip())
                .map(|a| a.port())
                .collect();
            let mut peer_hint_ports = vec![host_pub.port()];
            for a in ordered.iter().filter(|a| a.ip() == host_pub.ip()) {
                if !peer_hint_ports.contains(&a.port()) {
                    peer_hint_ports.push(a.port());
                }
            }
            spray_ports(
                birthday_punch,
                host_pub.ip(),
                token,
                &avoid,
                &peer_hint_ports,
            )
            .await;
        }
        std::future::pending::<()>().await;
    };

    let aux_probe_task = async {
        if role == BirthdayRole::ProbeAsSymmetric
            && let Some(host_pub) = host_pub_v4
        {
            return controller_probe(
                birthday_punch,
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

    let race_grace = tokio::time::sleep(CONNECT_RACE_GRACE);
    tokio::pin!(race_grace);
    let mut racing = false;

    let next_punch = tokio::time::sleep(Duration::ZERO);
    tokio::pin!(next_punch);
    let mut punch_iter = 0usize;
    let mut aux_done = !(role == BirthdayRole::ProbeAsSymmetric && host_pub_v4.is_some());

    let send_punch_to = |p: &Punch, kind: PathKind, addr: SocketAddr, pkt: &PunchPacket| {
        if kind == PathKind::PhysicalBypass && bypass::is_fake_or_tun_ip(addr.ip()) {
            return;
        }
        p.send_punch(addr, pkt);
        if !host_disco {
            p.send_raw(addr, &LEGACY_PUNCH);
        }
    };

    let mut winners: Vec<DialWin> = Vec::new();

    let timed_out = tokio::time::timeout(CONNECT_TIMEOUT, async {
        loop {
            tokio::select! {
                () = &mut spray_task => {}
                aux = &mut aux_probe_task, if !aux_done => {
                    aux_done = true;
                    if let Some((conn, aux_ep)) = aux {
                        winners.push(DialWin {
                            kind: birthday_kind,
                            conn,
                            method: "birthday_ctrl",
                            aux_ep: Some(aux_ep),
                        });
                        if !should_race
                            || diversity_satisfied(&winners, has_alt)
                            || (wan_done && attempts.is_empty() && aux_fallbacks.is_empty())
                        {
                            break;
                        }
                        if !racing {
                            racing = true;
                            race_grace.as_mut().reset(Instant::now() + CONNECT_RACE_GRACE);
                        }
                    } else if racing && wan_done && attempts.is_empty() && aux_fallbacks.is_empty() {
                        break;
                    }
                }
                () = &mut wan_grace, if !wan_done => {
                    wan_done = true;
                    for &addr in &punch_targets {
                        spawn_dial(
                            endpoint,
                            primary_kind,
                            DialSlot::Primary,
                            &config,
                            addr,
                            &mut attempts,
                            &mut dialed,
                        );
                        if let Some(alt_tr) = alt {
                            spawn_dial(
                                &alt_tr.endpoint,
                                alt_tr.kind,
                                DialSlot::Alt,
                                &config,
                                addr,
                                &mut attempts,
                                &mut dialed,
                            );
                        }
                    }
                    if racing && attempts.is_empty() && aux_fallbacks.is_empty() && aux_done {
                        break;
                    }
                }
                () = &mut race_grace, if racing => {
                    break;
                }
                () = &mut next_punch => {
                    for &addr in &punch_targets {
                        let pkt = PunchPacket::ping(token, rand::random());
                        send_punch_to(punch, primary_kind, addr, &pkt);
                        if let Some(alt_tr) = alt {
                            send_punch_to(&alt_tr.punch, alt_tr.kind, addr, &pkt);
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
                            spawn_dial(
                                endpoint,
                                primary_kind,
                                DialSlot::Primary,
                                &config,
                                from,
                                &mut attempts,
                                &mut dialed,
                            );
                        }
                        PunchKind::Pong | PunchKind::Ready => {
                            spawn_dial(
                                endpoint,
                                primary_kind,
                                DialSlot::Primary,
                                &config,
                                from,
                                &mut attempts,
                                &mut dialed,
                            );
                        }
                        PunchKind::AuxPing => {
                            let pong = PunchPacket::pong(token, ev.pkt.nonce, from);
                            punch.send_punch(from, &pong);
                            if !dialed.contains(&(DialSlot::Primary, from))
                                && aux_scheduled.len() < MAX_DIALS
                                && aux_scheduled.insert((DialSlot::Primary, from))
                            {
                                aux_fallbacks.spawn(async move {
                                    tokio::time::sleep(AUX_PING_FALLBACK_DELAY).await;
                                    (DialSlot::Primary, from)
                                });
                            }
                        }
                    }
                }
                ev = async {
                    match alt_punch_rx.as_mut() {
                        Some(rx) => rx.recv().await,
                        None => std::future::pending().await,
                    }
                } => {
                    let Some(ev) = ev else {
                        alt_punch_rx = None;
                        continue;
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
                    if let Some(alt_tr) = alt {
                        match ev.pkt.kind {
                            PunchKind::Ping => {
                                let pong = PunchPacket::pong(token, ev.pkt.nonce, from);
                                alt_tr.punch.send_punch(from, &pong);
                                spawn_dial(
                                    &alt_tr.endpoint,
                                    alt_tr.kind,
                                    DialSlot::Alt,
                                    &config,
                                    from,
                                    &mut attempts,
                                    &mut dialed,
                                );
                            }
                            PunchKind::Pong | PunchKind::Ready => {
                                spawn_dial(
                                    &alt_tr.endpoint,
                                    alt_tr.kind,
                                    DialSlot::Alt,
                                    &config,
                                    from,
                                    &mut attempts,
                                    &mut dialed,
                                );
                            }
                            PunchKind::AuxPing => {
                                let pong = PunchPacket::pong(token, ev.pkt.nonce, from);
                                alt_tr.punch.send_punch(from, &pong);
                                if !dialed.contains(&(DialSlot::Alt, from))
                                    && aux_scheduled.len() < MAX_DIALS
                                    && aux_scheduled.insert((DialSlot::Alt, from))
                                {
                                    aux_fallbacks.spawn(async move {
                                        tokio::time::sleep(AUX_PING_FALLBACK_DELAY).await;
                                        (DialSlot::Alt, from)
                                    });
                                }
                            }
                        }
                    }
                }
                Some(res) = aux_fallbacks.join_next(), if !aux_fallbacks.is_empty() => {
                    if let Ok((slot, addr)) = res {
                        match slot {
                            DialSlot::Primary => {
                                spawn_dial(
                                    endpoint,
                                    primary_kind,
                                    DialSlot::Primary,
                                    &config,
                                    addr,
                                    &mut attempts,
                                    &mut dialed,
                                );
                            }
                            DialSlot::Alt => {
                                if let Some(alt_tr) = alt {
                                    spawn_dial(
                                        &alt_tr.endpoint,
                                        alt_tr.kind,
                                        DialSlot::Alt,
                                        &config,
                                        addr,
                                        &mut attempts,
                                        &mut dialed,
                                    );
                                }
                            }
                        }
                    }
                }
                Some(done) = attempts.join_next(), if !attempts.is_empty() => {
                    if let Ok(Ok((kind, conn))) = done {
                        let peer_addr = canonical(conn.remote_address());
                        let method = classify_method(
                            peer_addr,
                            role,
                            &prflx_targets,
                            &ordered,
                            &seq_predicted,
                            ctrl_nat,
                            ours,
                        );
                        winners.push(DialWin {
                            kind,
                            conn,
                            method,
                            aux_ep: None,
                        });
                        if !should_race
                            || diversity_satisfied(&winners, has_alt)
                            || (wan_done && attempts.is_empty() && aux_fallbacks.is_empty() && aux_done)
                        {
                            break;
                        }
                        if !racing {
                            racing = true;
                            race_grace.as_mut().reset(Instant::now() + CONNECT_RACE_GRACE);
                        }
                    } else if racing
                        && wan_done
                        && attempts.is_empty()
                        && aux_fallbacks.is_empty()
                        && aux_done
                    {
                        break;
                    }
                }
            }
        }
    })
    .await
    .is_err();

    while let Some(res) = attempts.try_join_next() {
        if let Ok(Ok((_, extra))) = res {
            extra.close(0u32.into(), b"lost");
        }
    }

    if winners.is_empty() {
        let _ = timed_out;
        return Err(anyhow::anyhow!("timed out connecting the direct path"));
    }

    winners.sort_by(|a, b| {
        score_winner(a, ours)
            .total_cmp(&score_winner(b, ours))
            .then_with(|| (b.kind == PathKind::PhysicalBypass).cmp(&(a.kind == PathKind::PhysicalBypass)))
    });

    let mut iter = winners.into_iter();
    let primary = iter.next().unwrap();
    let mut secondary: Option<DialWin> = None;
    for mut w in iter {
        if secondary.is_none() && is_path_diverse(&primary, &w) {
            secondary = Some(w);
        } else {
            w.conn.close(0u32.into(), b"lost");
            drop(w.aux_ep.take());
        }
    }

    Ok((primary, secondary))
}

fn spawn_dial(
    endpoint: &Endpoint,
    kind: PathKind,
    slot: DialSlot,
    config: &quinn::ClientConfig,
    addr: SocketAddr,
    attempts: &mut JoinSet<Result<(PathKind, Connection)>>,
    dialed: &mut HashSet<(DialSlot, SocketAddr)>,
) {
    let addr = canonical(addr);
    if kind == PathKind::PhysicalBypass && bypass::is_fake_or_tun_ip(addr.ip()) {
        return;
    }
    if dialed.len() >= MAX_DIALS || !dialed.insert((slot, addr)) {
        return;
    }
    match endpoint.connect_with(config.clone(), addr, SERVER_NAME) {
        Ok(connecting) => {
            attempts.spawn(async move { Ok((kind, connecting.await?)) });
        }
        Err(e) => {
            debug!(%addr, kind = kind.label(), "skipping unusable direct candidate: {e:#}");
        }
    }
}
