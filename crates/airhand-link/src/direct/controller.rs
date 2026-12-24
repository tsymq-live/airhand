#[cfg(any(windows, test))]
mod v6;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_proto::SessionLane;
use airhand_proto::session::DirectOffer;
use anyhow::{Context, Result};
use quinn::{Connection, Endpoint};
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use super::birthday::{controller_probe, spray_ports};
use super::nat::{NatKind, NatProfile, probe_nat};
use super::portmap::PortMapper;
use super::punch::{PunchKind, PunchPacket, derive_token, sequential_ports};
use super::tls::{self, Cert, SERVER_NAME, client_config};
use super::{
    DirectPathHint, DirectPathStore, Paths, Punch, candidates, canonical,
    distinct_public_v4_targets, is_global_unicast_ipv6, is_hint_priority_addr, is_local_or_private,
    is_same_lan, is_tunnel_transition_ipv6, merge_candidates, order_peer_candidates_with_hint,
    same_network_endpoint, usable,
};
use crate::bypass;
use crate::debug::{ControllerDirectState, canonical_addr};
use crate::lanes::{Feed, Via, accept_direct_via, open_lane};
use crate::net::DirectTransport;
use crate::paths::PathKind;
use crate::tasks::OwnedTask;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
const DIAL_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(4);
const WAN_CONNECT_GRACE: Duration = Duration::from_millis(180);
const MIN_EXPLORE_WAIT: Duration = Duration::from_millis(1500);
const SPRAY_SETTLE_WAIT: Duration = Duration::from_millis(1500);
const AUX_PING_FALLBACK_DELAY: Duration = Duration::from_millis(150);
const FAST_PUNCH_EVERY: Duration = Duration::from_millis(80);
const FAST_PUNCHES: usize = 8;
const SLOW_PUNCH_EVERY: Duration = Duration::from_millis(250);
const MAX_SEQ_TARGETS: usize = 16;
const SECONDARY_ATTACH_DELAY: Duration = Duration::from_millis(80);
const MAX_ARRIVING: usize = 64;
const EXPECT_QUEUE: usize = 32;

#[derive(Default)]
struct CtrlHubState {
    offering: usize,
    expecting: HashMap<[u8; 32], mpsc::Sender<(Connection, PathKind)>>,
}

pub(crate) struct ControllerDirectHub {
    cert: Cert,
    state: Mutex<CtrlHubState>,
    expected: Notify,
}

struct CtrlOffering(Arc<ControllerDirectHub>);

impl Drop for CtrlOffering {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().offering -= 1;
    }
}

struct CtrlExpecting(
    Arc<ControllerDirectHub>,
    [u8; 32],
    mpsc::Sender<(Connection, PathKind)>,
);

impl Drop for CtrlExpecting {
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

impl ControllerDirectHub {
    pub(crate) fn start(
        endpoint: &Endpoint,
        primary_kind: PathKind,
        alt: Option<&DirectTransport>,
    ) -> Result<(Arc<Self>, OwnedTask<()>)> {
        let cert = Cert::generate()?;
        let srv_cfg = tls::server_config(&cert)?;
        endpoint.set_server_config(Some(srv_cfg.clone()));
        if let Some(a) = alt {
            a.endpoint.set_server_config(Some(srv_cfg));
        }

        let hub = Arc::new(Self {
            cert,
            state: Mutex::default(),
            expected: Notify::new(),
        });
        let primary_ep = endpoint.clone();
        let alt_ep = alt.map(|a| (a.endpoint.clone(), a.kind));
        let hub_primary = hub.clone();
        let hub_alt = hub.clone();
        let task = OwnedTask(tokio::spawn(async move {
            let primary_fut = hub_primary.accept_on(primary_ep, primary_kind);
            if let Some((a_ep, a_kind)) = alt_ep {
                let alt_fut = hub_alt.accept_on(a_ep, a_kind);
                tokio::join!(primary_fut, alt_fut);
            } else {
                primary_fut.await;
            }
        }));
        Ok((hub, task))
    }

    pub(crate) fn cert(&self) -> &Cert {
        &self.cert
    }

    fn offering(self: &Arc<Self>) -> CtrlOffering {
        self.state.lock().unwrap().offering += 1;
        CtrlOffering(self.clone())
    }

    fn expect(
        self: &Arc<Self>,
        host: [u8; 32],
    ) -> (mpsc::Receiver<(Connection, PathKind)>, CtrlExpecting) {
        let (tx, rx) = mpsc::channel(EXPECT_QUEUE);
        self.state.lock().unwrap().expecting.insert(host, tx.clone());
        self.expected.notify_waiters();
        (rx, CtrlExpecting(self.clone(), host, tx))
    }

    async fn accept_on(self: Arc<Self>, endpoint: Endpoint, kind: PathKind) {
        let arriving = Arc::new(Semaphore::new(MAX_ARRIVING));
        let mut tasks = JoinSet::new();
        while let Some(incoming) = endpoint.accept().await {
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
                match tokio::time::timeout(CONNECT_TIMEOUT, hub.arrive(incoming, kind)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => debug!(%from, "refused a reverse direct connection: {e:#}"),
                    Err(_) => {
                        debug!(%from, "a reverse direct connection isn't expected by any session")
                    }
                }
            });
        }
    }

    async fn arrive(&self, incoming: quinn::Incoming, kind: PathKind) -> Result<()> {
        let conn = incoming.accept()?.await?;
        let fp = tls::peer_fingerprint(&conn).context("no client certificate")?;
        loop {
            let expected = self.expected.notified();
            tokio::pin!(expected);
            expected.as_mut().enable();
            let to = self.state.lock().unwrap().expecting.get(&fp).cloned();
            if let Some(to) = to {
                return to
                    .send((conn, kind))
                    .await
                    .ok()
                    .context("the session ended");
            }
            expected.await;
        }
    }
}

pub(crate) struct Session {
    pub endpoint: Endpoint,
    pub punch: Punch,
    pub primary_kind: PathKind,
    pub alt: Option<DirectTransport>,
    pub hub: Option<Arc<ControllerDirectHub>>,
    pub reflectors: Arc<Mutex<Vec<SocketAddr>>>,
    pub bypass_reflectors: Arc<Mutex<Vec<SocketAddr>>>,
    pub portmap: Arc<PortMapper>,
    pub session_id: u64,
    pub peer_key: [u8; 32],
    pub direct_hints: Arc<dyn DirectPathStore>,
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
    Both,
}

const OFFER_COOLDOWN: Duration = Duration::from_secs(1);
const MAX_PRFLX_TARGETS: usize = 32;
const MAX_DIALS_PER_SLOT: usize = 64;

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

struct ActiveSlot {
    win: DialWin,
    tasks: Vec<OwnedTask<()>>,
}

fn close_dial_win(mut win: DialWin, reason: &'static [u8]) {
    win.conn.close(0u32.into(), reason);
    drop(win.aux_ep.take());
}

fn select_ctrl_birthday_role(
    ctrl_kind: NatKind,
    host_kind: NatKind,
    round: u32,
    early_birthday: bool,
) -> BirthdayRole {
    if round < 2 && !early_birthday {
        return BirthdayRole::None;
    }
    if (host_kind.is_symmetric() && ctrl_kind.is_symmetric())
        || (host_kind.is_cone_like() && ctrl_kind.is_cone_like())
    {
        return BirthdayRole::None;
    }
    if (host_kind.is_cone_like() && ctrl_kind.is_symmetric())
        || (host_kind == NatKind::Unknown && ctrl_kind.is_symmetric())
        || (host_kind.is_cone_like() && ctrl_kind == NatKind::Unknown)
    {
        return BirthdayRole::ProbeAsSymmetric;
    }
    if (host_kind.is_symmetric() && ctrl_kind.is_cone_like())
        || (host_kind.is_symmetric() && ctrl_kind == NatKind::Unknown)
        || (host_kind == NatKind::Unknown && ctrl_kind.is_cone_like())
    {
        return BirthdayRole::SprayAsCone;
    }
    BirthdayRole::Both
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
        let nat = probe_nat(punch, observed, &refl_primary, primary_pm, round).await;
        let cands = candidates(endpoint, relay, &nat, round, punch.uplink()).await;
        (nat, cands)
    };

    if let Some(alt_tr) = alt {
        let refl_alt = reflectors_for(alt_tr.kind, reflectors, bypass_reflectors);
        let alt_fut = async {
            let nat = super::nat::probe_socket(&alt_tr.punch, observed, &refl_alt, alt_pm, false, round).await;
            let cands =
                candidates(&alt_tr.endpoint, relay, &nat, round, alt_tr.punch.uplink()).await;
            (nat, cands)
        };
        let ((p_nat, p_cands), (a_nat, a_cands)) = tokio::join!(primary_fut, alt_fut);
        let merged = if alt_tr.kind == PathKind::PhysicalBypass
            && primary_kind != PathKind::PhysicalBypass
        {
            merge_candidates(a_cands, p_cands)
        } else {
            merge_candidates(p_cands, a_cands)
        };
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
        hub,
        reflectors,
        bypass_reflectors,
        portmap,
        session_id,
        peer_key,
        direct_hints,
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
    let (hub, _hub_task) = match hub {
        Some(h) => (h, None),
        None => match ControllerDirectHub::start(&endpoint, primary_kind, alt.as_ref()) {
            Ok((h, t)) => (h, Some(t)),
            Err(e) => {
                warn!(session_id, "direct paths are unavailable: {e:#}");
                return;
            }
        },
    };
    let cert = hub.cert();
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

        let fresh = if super::recovery::refresh_due(offer.round, true) {
            super::recovery::refresh(&punch, alt.as_ref(), cert, offer.round, "controller").await
        } else {
            None
        };
        let _listener = fresh.as_ref().map(|tr| OwnedTask(tokio::spawn(
            hub.clone().accept_on(tr.endpoint.clone(), tr.kind)
        )));
        let initial_alt = fresh.as_ref().or(alt.as_ref());
        let mapper = if fresh.is_some() { PortMapper::disabled() } else { portmap.clone() };
        let initial_hint = direct_hints.load(&peer_key);

        let (primary_nat, alt_nat, ours) = gather_ctrl_nat_and_candidates(
            &endpoint,
            &punch,
            primary_kind,
            initial_alt,
            paths.relay(),
            &reflectors,
            &bypass_reflectors,
            &mapper,
            observed,
            offer.round,
        )
        .await;

        let token = derive_token(&offer.cert, &cert.fingerprint, offer.round);
        #[cfg(windows)]
        let mut ours = ours;
        #[cfg(windows)]
        let race = v6::Race::prepare(&hub, &punch, initial_alt, &offer, &mut ours, token);
        let alt_kind = initial_alt.map(|a| a.kind);
        let effective_nat = select_effective_nat(primary_kind, &primary_nat, alt_kind, alt_nat.as_ref());
        let display_observed = select_display_observed(primary_kind, &primary_nat, alt_kind, alt_nat.as_ref());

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

        let (punch_rx, _punch_guard) = punch.register(token);
        let (alt_punch_rx, _alt_punch_guard) = match initial_alt {
            Some(a) => {
                let (rx, guard) = a.punch.register(token);
                (Some(rx), Some(guard))
            }
            None => (None, None),
        };
        let offering = hub.offering();
        let (arrived, expecting) = hub.expect(offer.cert);

        debug!(
            session_id,
            round = offer.round,
            nat = ?effective_nat.kind,
            ?ours,
            theirs = ?offer.addrs,
            has_hint = initial_hint.is_some(),
            "the host offers a direct path"
        );
        answer(DirectOffer {
            round: offer.round,
            addrs: ours.clone(),
            cert: cert.fingerprint,
            nat: effective_nat.to_wire(),
        });

        let (prov_tx, mut prov_rx) = mpsc::channel::<DialWin>(1);
        let mut prov_open = true;
        let mut primary_slot: Option<ActiveSlot> = None;
        let mut secondary_slot: Option<ActiveSlot> = None;
        let mut pending_upgrade: Option<DirectOffer> = None;
        let mut interrupted_offer: Option<Option<DirectOffer>> = None;

        let conn_res = {
            let round_fut = connect_round(
                &endpoint,
                &punch,
                primary_kind,
                initial_alt,
                cert,
                &offer,
                effective_nat,
                &ours,
                #[cfg(windows)]
                race,
                token,
                punch_rx,
                alt_punch_rx,
                arrived,
                &debug,
                initial_hint.as_ref(),
                Some(prov_tx),
            );
            tokio::pin!(round_fut);
            loop {
                tokio::select! {
                    c = &mut round_fut => break Some(c),
                    prov = prov_rx.recv(), if prov_open => match prov {
                        Some(pwin) => {
                            match open_lane(&pwin.conn, session_id, SessionLane::Control).await {
                                Ok(send) => {
                                    info!(
                                        session_id,
                                        peer = %pwin.conn.remote_address(),
                                        kind = pwin.kind.label(),
                                        method = pwin.method,
                                        "provisional direct path connected; continuing full exploration"
                                    );
                                    primary_slot = Some(attach_ctrl_slot(
                                        Via::Direct,
                                        pwin,
                                        send,
                                        session_id,
                                        &paths,
                                        &feed,
                                    ));
                                    paths.set_media(Via::Direct);
                                    sync_ctrl_debug(
                                        &debug,
                                        &paths,
                                        primary_slot.as_ref(),
                                        secondary_slot.as_ref(),
                                    );
                                }
                                Err(e) => {
                                    debug!(session_id, "provisional direct lane open failed: {e:#}");
                                }
                            }
                        }
                        None => prov_open = false,
                    },
                    e = slot_closed(&primary_slot) => {
                        info!(session_id, "provisional direct path closed during exploration: {e}");
                        detach_ctrl_slot(Via::Direct, &mut primary_slot, &paths);
                        sync_ctrl_debug(&debug, &paths, primary_slot.as_ref(), secondary_slot.as_ref());
                    }
                    o = recv_newer_offer(&mut offers, last_round) => {
                        interrupted_offer = Some(o);
                        break None;
                    }
                }
            }
        };
        drop(expecting);
        drop(offering);
        drop(_punch_guard);
        drop(_alt_punch_guard);

        if let Some(io) = interrupted_offer {
            match io {
                None => {
                    detach_all_slots(&mut primary_slot, &mut secondary_slot, &paths, &debug);
                    return;
                }
                Some(up) => {
                    if primary_slot.is_some() {
                        pending_upgrade = Some(up);
                    } else {
                        next = Some(up);
                        continue;
                    }
                }
            }
        } else {
            let conn_res = conn_res.expect("round_fut completed when not interrupted");
            match conn_res {
                Err(e) => {
                    if primary_slot.is_none() {
                        debug!(session_id, "no direct path this round: {e:#}");
                        continue;
                    }
                    debug!(session_id, "full exploration finished after provisional without other candidates: {e:#}");
                    if let Some(ref ps) = primary_slot {
                        direct_hints.save(
                            &peer_key,
                            DirectPathHint::new(
                                ps.win.kind,
                                ps.win.conn.remote_address(),
                                ps.win.method,
                                conn_rtt_ms(&ps.win.conn),
                            ),
                        );
                    }
                }
                Ok((opt_primary, mut opt_secondary)) => {
                    let prov_id = primary_slot.as_ref().map(|s| s.win.conn.stable_id());
                    let mut final_standby: Option<(Via, DialWin)> = None;

                    if prov_id.is_none() {
                        match open_lane(&opt_primary.conn, session_id, SessionLane::Control).await {
                            Ok(send) => {
                                info!(
                                    session_id,
                                    peer = %opt_primary.conn.remote_address(),
                                    kind = opt_primary.kind.label(),
                                    method = opt_primary.method,
                                    "direct path established"
                                );
                                direct_hints.save(
                                    &peer_key,
                                    DirectPathHint::new(
                                        opt_primary.kind,
                                        opt_primary.conn.remote_address(),
                                        opt_primary.method,
                                        conn_rtt_ms(&opt_primary.conn),
                                    ),
                                );
                                primary_slot = Some(attach_ctrl_slot(
                                    Via::Direct,
                                    opt_primary,
                                    send,
                                    session_id,
                                    &paths,
                                    &feed,
                                ));
                                paths.set_media(Via::Direct);
                                sync_ctrl_debug(
                                    &debug,
                                    &paths,
                                    primary_slot.as_ref(),
                                    secondary_slot.as_ref(),
                                );
                                if let Some(sec) = opt_secondary.take() {
                                    final_standby = Some((Via::DirectAlt, sec));
                                }
                            }
                            Err(e) => {
                                debug!(session_id, "can't open the direct lanes on primary: {e:#}");
                                close_dial_win(opt_primary, b"lanes");
                                if let Some(sec) = opt_secondary.take() {
                                    match open_lane(&sec.conn, session_id, SessionLane::Control).await {
                                        Ok(s2) => {
                                            direct_hints.save(
                                                &peer_key,
                                                DirectPathHint::new(
                                                    sec.kind,
                                                    sec.conn.remote_address(),
                                                    sec.method,
                                                    conn_rtt_ms(&sec.conn),
                                                ),
                                            );
                                            primary_slot = Some(attach_ctrl_slot(
                                                Via::Direct,
                                                sec,
                                                s2,
                                                session_id,
                                                &paths,
                                                &feed,
                                            ));
                                            paths.set_media(Via::Direct);
                                            sync_ctrl_debug(
                                                &debug,
                                                &paths,
                                                primary_slot.as_ref(),
                                                secondary_slot.as_ref(),
                                            );
                                        }
                                        Err(e2) => {
                                            debug!(session_id, "can't open direct lanes on fallback secondary: {e2:#}");
                                            close_dial_win(sec, b"lanes");
                                            continue;
                                        }
                                    }
                                } else {
                                    continue;
                                }
                            }
                        }
                    } else if prov_id == Some(opt_primary.conn.stable_id()) {
                        if let Some(ref mut ps) = primary_slot {
                            ps.win.method = opt_primary.method;
                            direct_hints.save(
                                &peer_key,
                                DirectPathHint::new(
                                    ps.win.kind,
                                    ps.win.conn.remote_address(),
                                    ps.win.method,
                                    conn_rtt_ms(&ps.win.conn),
                                ),
                            );
                        }
                        drop(opt_primary);
                        paths.set_media(Via::Direct);
                        sync_ctrl_debug(
                            &debug,
                            &paths,
                            primary_slot.as_ref(),
                            secondary_slot.as_ref(),
                        );
                        if let Some(sec) = opt_secondary.take() {
                            final_standby = Some((Via::DirectAlt, sec));
                        }
                    } else if opt_secondary
                        .as_ref()
                        .is_some_and(|s| Some(s.conn.stable_id()) == prov_id)
                    {
                        let sec = opt_secondary.take().unwrap();
                        if let Some(ref mut ps) = primary_slot {
                            ps.win.method = sec.method;
                        }
                        drop(sec);
                        match open_lane(&opt_primary.conn, session_id, SessionLane::Control).await {
                            Ok(p_send) => {
                                info!(
                                    session_id,
                                    peer = %opt_primary.conn.remote_address(),
                                    kind = opt_primary.kind.label(),
                                    method = opt_primary.method,
                                    "promoted optimal direct path alongside provisional standby"
                                );
                                direct_hints.save(
                                    &peer_key,
                                    DirectPathHint::new(
                                        opt_primary.kind,
                                        opt_primary.conn.remote_address(),
                                        opt_primary.method,
                                        conn_rtt_ms(&opt_primary.conn),
                                    ),
                                );
                                secondary_slot = Some(attach_ctrl_slot(
                                    Via::DirectAlt,
                                    opt_primary,
                                    p_send,
                                    session_id,
                                    &paths,
                                    &feed,
                                ));
                                paths.set_media(Via::DirectAlt);
                                sync_ctrl_debug(
                                    &debug,
                                    &paths,
                                    primary_slot.as_ref(),
                                    secondary_slot.as_ref(),
                                );
                            }
                            Err(e) => {
                                debug!(session_id, "optimal direct lane open failed, keeping provisional: {e:#}");
                                close_dial_win(opt_primary, b"lanes");
                                paths.set_media(Via::Direct);
                                if let Some(ref ps) = primary_slot {
                                    direct_hints.save(
                                        &peer_key,
                                        DirectPathHint::new(
                                            ps.win.kind,
                                            ps.win.conn.remote_address(),
                                            ps.win.method,
                                            conn_rtt_ms(&ps.win.conn),
                                        ),
                                    );
                                }
                                sync_ctrl_debug(
                                    &debug,
                                    &paths,
                                    primary_slot.as_ref(),
                                    secondary_slot.as_ref(),
                                );
                            }
                        }
                    } else {
                        match open_lane(&opt_primary.conn, session_id, SessionLane::Control).await {
                            Ok(p_send) => {
                                info!(
                                    session_id,
                                    peer = %opt_primary.conn.remote_address(),
                                    kind = opt_primary.kind.label(),
                                    method = opt_primary.method,
                                    "promoted optimal direct path after full exploration"
                                );
                                direct_hints.save(
                                    &peer_key,
                                    DirectPathHint::new(
                                        opt_primary.kind,
                                        opt_primary.conn.remote_address(),
                                        opt_primary.method,
                                        conn_rtt_ms(&opt_primary.conn),
                                    ),
                                );
                                secondary_slot = Some(attach_ctrl_slot(
                                    Via::DirectAlt,
                                    opt_primary,
                                    p_send,
                                    session_id,
                                    &paths,
                                    &feed,
                                ));
                                paths.set_media(Via::DirectAlt);
                                let mut offers_closed = false;
                                match wait_secondary_delay(
                                    SECONDARY_ATTACH_DELAY,
                                    &secondary_slot,
                                    &mut offers,
                                    last_round,
                                )
                                .await
                                {
                                    DelayStop::Ready => {}
                                    DelayStop::ActiveClosed(_) => {
                                        detach_ctrl_slot(
                                            Via::DirectAlt,
                                            &mut secondary_slot,
                                            &paths,
                                        );
                                    }
                                    DelayStop::NewOffer(up) => {
                                        pending_upgrade = Some(up);
                                    }
                                    DelayStop::OffersClosed => {
                                        next = None;
                                        offers_closed = true;
                                    }
                                }
                                if offers_closed {
                                    if let Some(sec) = opt_secondary.take() {
                                        close_dial_win(sec, b"closed");
                                    }
                                    detach_all_slots(
                                        &mut primary_slot,
                                        &mut secondary_slot,
                                        &paths,
                                        &debug,
                                    );
                                    if next.is_none() && offers.is_closed() {
                                        return;
                                    }
                                    continue;
                                }
                                if secondary_slot.is_some() {
                                    detach_ctrl_slot(Via::Direct, &mut primary_slot, &paths);
                                    if let Some(sec) = opt_secondary.take() {
                                        final_standby = Some((Via::Direct, sec));
                                    }
                                } else {
                                    paths.set_media(Via::Direct);
                                    if let Some(sec) = opt_secondary.take() {
                                        final_standby = Some((Via::DirectAlt, sec));
                                    }
                                }
                                sync_ctrl_debug(
                                    &debug,
                                    &paths,
                                    primary_slot.as_ref(),
                                    secondary_slot.as_ref(),
                                );
                            }
                            Err(e) => {
                                debug!(session_id, "optimal direct lane open failed, keeping provisional: {e:#}");
                                close_dial_win(opt_primary, b"lanes");
                                if let Some(ref ps) = primary_slot {
                                    direct_hints.save(
                                        &peer_key,
                                        DirectPathHint::new(
                                            ps.win.kind,
                                            ps.win.conn.remote_address(),
                                            ps.win.method,
                                            conn_rtt_ms(&ps.win.conn),
                                        ),
                                    );
                                }
                                if let Some(sec) = opt_secondary.take() {
                                    final_standby = Some((Via::DirectAlt, sec));
                                }
                            }
                        }
                    }

                    if let Some((sec_via, sec)) = final_standby {
                        let active_via = match sec_via {
                            Via::DirectAlt => Via::Direct,
                            Via::Direct => Via::DirectAlt,
                            Via::Relay => unreachable!(),
                        };
                        let stop = {
                            let active_slot = match active_via {
                                Via::Direct => &primary_slot,
                                Via::DirectAlt => &secondary_slot,
                                Via::Relay => unreachable!(),
                            };
                            wait_secondary_delay(
                                SECONDARY_ATTACH_DELAY,
                                active_slot,
                                &mut offers,
                                last_round,
                            )
                            .await
                        };
                        let mut active_survived = true;
                        let mut offers_closed = false;
                        match stop {
                            DelayStop::Ready => {}
                            DelayStop::ActiveClosed(e) => {
                                info!(session_id, "primary direct path closed before secondary attach: {e}");
                                active_survived = false;
                                match active_via {
                                    Via::Direct => detach_ctrl_slot(Via::Direct, &mut primary_slot, &paths),
                                    Via::DirectAlt => {
                                        detach_ctrl_slot(Via::DirectAlt, &mut secondary_slot, &paths)
                                    }
                                    Via::Relay => unreachable!(),
                                }
                                sync_ctrl_debug(
                                    &debug,
                                    &paths,
                                    primary_slot.as_ref(),
                                    secondary_slot.as_ref(),
                                );
                            }
                            DelayStop::NewOffer(up) => {
                                pending_upgrade = Some(up);
                            }
                            DelayStop::OffersClosed => {
                                next = None;
                                offers_closed = true;
                            }
                        }
                        if offers_closed {
                            close_dial_win(sec, b"closed");
                            detach_all_slots(
                                &mut primary_slot,
                                &mut secondary_slot,
                                &paths,
                                &debug,
                            );
                            if next.is_none() && offers.is_closed() {
                                return;
                            }
                            continue;
                        }
                        match open_lane(&sec.conn, session_id, SessionLane::Control).await {
                            Ok(sec_send) => {
                                info!(
                                    session_id,
                                    slot = ?sec_via,
                                    peer = %sec.conn.remote_address(),
                                    kind = sec.kind.label(),
                                    method = sec.method,
                                    "secondary direct path attached (hot standby)"
                                );
                                let slot = attach_ctrl_slot(
                                    sec_via,
                                    sec,
                                    sec_send,
                                    session_id,
                                    &paths,
                                    &feed,
                                );
                                match sec_via {
                                    Via::Direct => primary_slot = Some(slot),
                                    Via::DirectAlt => secondary_slot = Some(slot),
                                    Via::Relay => unreachable!(),
                                }
                                if active_survived {
                                    paths.set_media(active_via);
                                } else {
                                    paths.set_media(sec_via);
                                }
                                sync_ctrl_debug(
                                    &debug,
                                    &paths,
                                    primary_slot.as_ref(),
                                    secondary_slot.as_ref(),
                                );
                            }
                            Err(e) => {
                                debug!(session_id, "secondary direct lane open failed: {e:#}");
                                close_dial_win(sec, b"lanes");
                            }
                        }
                    }
                }
            }
        }

        'connected: while primary_slot.is_some() || secondary_slot.is_some() {
            let mut incoming_offer = match pending_upgrade.take() {
                Some(up) => up,
                None => tokio::select! {
                    e = slot_closed(&primary_slot) => {
                        info!(session_id, "primary direct path closed: {e}");
                        detach_ctrl_slot(Via::Direct, &mut primary_slot, &paths);
                        if secondary_slot.is_some() {
                            paths.set_media(Via::DirectAlt);
                        }
                        sync_ctrl_debug(&debug, &paths, primary_slot.as_ref(), secondary_slot.as_ref());
                        continue;
                    }
                    e = slot_closed(&secondary_slot) => {
                        info!(session_id, "secondary direct path closed: {e}");
                        detach_ctrl_slot(Via::DirectAlt, &mut secondary_slot, &paths);
                        if primary_slot.is_some() {
                            paths.set_media(Via::Direct);
                        }
                        sync_ctrl_debug(&debug, &paths, primary_slot.as_ref(), secondary_slot.as_ref());
                        continue;
                    }
                    o = recv_newer_offer(&mut offers, last_round) => match o {
                        Some(o) => o,
                        None => {
                            next = None;
                            break 'connected;
                        }
                    }
                },
            };

            'upgrade: loop {
                if incoming_offer.round <= last_round {
                    break 'upgrade;
                }
                if let Some(prev) = last_offer_at {
                    let elapsed = prev.elapsed();
                    if elapsed < OFFER_COOLDOWN {
                        let cooldown = tokio::time::sleep(OFFER_COOLDOWN - elapsed);
                        tokio::pin!(cooldown);
                        loop {
                            if primary_slot.is_none() && secondary_slot.is_none() {
                                next = Some(incoming_offer);
                                break 'connected;
                            }
                            tokio::select! {
                                () = &mut cooldown => break,
                                e = slot_closed(&primary_slot) => {
                                    info!(session_id, "primary direct path closed: {e}");
                                    detach_ctrl_slot(Via::Direct, &mut primary_slot, &paths);
                                    if secondary_slot.is_some() {
                                        paths.set_media(Via::DirectAlt);
                                    }
                                    sync_ctrl_debug(&debug, &paths, primary_slot.as_ref(), secondary_slot.as_ref());
                                }
                                e = slot_closed(&secondary_slot) => {
                                    info!(session_id, "secondary direct path closed: {e}");
                                    detach_ctrl_slot(Via::DirectAlt, &mut secondary_slot, &paths);
                                    if primary_slot.is_some() {
                                        paths.set_media(Via::Direct);
                                    }
                                    sync_ctrl_debug(&debug, &paths, primary_slot.as_ref(), secondary_slot.as_ref());
                                }
                                o = recv_newer_offer(&mut offers, last_round) => match o {
                                    Some(n) => {
                                        incoming_offer = n;
                                        continue 'upgrade;
                                    }
                                    None => {
                                        next = None;
                                        break 'connected;
                                    }
                                }
                            }
                        }
                    }
                }
                if primary_slot.is_none() && secondary_slot.is_none() {
                    next = Some(incoming_offer);
                    break 'connected;
                }

                let up_offer = incoming_offer;
                last_round = up_offer.round;
                last_offer_at = Some(Instant::now());
                let up_hint = direct_hints.load(&peer_key);

                let mut next_offer: Option<DirectOffer> = None;
                let degraded = [primary_slot.as_ref(), secondary_slot.as_ref()]
                    .into_iter().flatten().all(|slot| slot.win.kind == PathKind::System
                        || super::select::connection_score(&slot.win.conn) >= super::recovery::HIGH_COST_MS);
                let upgrade_out = {
                    let upgrade_fut = async {
                        let fresh = if super::recovery::refresh_due(up_offer.round, degraded) {
                            super::recovery::refresh(&punch, alt.as_ref(), cert, up_offer.round, "controller").await
                        } else {
                            None
                        };
                        let _listener = fresh.as_ref().map(|tr| OwnedTask(tokio::spawn(
                            hub.clone().accept_on(tr.endpoint.clone(), tr.kind)
                        )));
                        let alt = fresh.as_ref().or(alt.as_ref());
                        let mapper = if fresh.is_some() { PortMapper::disabled() } else { portmap.clone() };
                        let (p_nat, a_nat, up_ours) = gather_ctrl_nat_and_candidates(
                            &endpoint,
                            &punch,
                            primary_kind,
                            alt,
                            paths.relay(),
                            &reflectors,
                            &bypass_reflectors,
                            &mapper,
                            observed,
                            up_offer.round,
                        )
                        .await;
                        let token = derive_token(&up_offer.cert, &cert.fingerprint, up_offer.round);
                        #[cfg(windows)]
                        let mut up_ours = up_ours;
                        #[cfg(windows)]
                        let race = v6::Race::prepare(&hub, &punch, alt, &up_offer, &mut up_ours, token);
                        let alt_kind = alt.map(|a| a.kind);
                        let eff_nat = select_effective_nat(primary_kind, &p_nat, alt_kind, a_nat.as_ref());
                        let disp_obs = select_display_observed(primary_kind, &p_nat, alt_kind, a_nat.as_ref());
                        {
                            let mut d = debug.lock().unwrap();
                            d.observed_addr = Some(canonical_addr(disp_obs));
                            d.nat_type = Some(eff_nat.kind.label().to_string());
                            d.port_mapped_addr = p_nat
                                .port_mapped
                                .or_else(|| a_nat.as_ref().and_then(|a| a.port_mapped))
                                .map(canonical_addr);
                            d.local_candidates =
                                up_ours.iter().copied().map(canonical_addr).collect();
                            d.peer_candidates = up_offer
                                .addrs
                                .iter()
                                .copied()
                                .map(canonical_addr)
                                .collect();
                        }

                        let (punch_rx, _punch_guard) = punch.register(token);
                        let (alt_punch_rx, _alt_punch_guard) = match alt {
                            Some(a) => {
                                let (rx, guard) = a.punch.register(token);
                                (Some(rx), Some(guard))
                            }
                            None => (None, None),
                        };
                        let offering = hub.offering();
                        let (arrived, expecting) = hub.expect(up_offer.cert);

                        debug!(
                            session_id,
                            round = up_offer.round,
                            "running non-disruptive direct path upgrade"
                        );
                        answer(DirectOffer {
                            round: up_offer.round,
                            addrs: up_ours.clone(),
                            cert: cert.fingerprint,
                            nat: eff_nat.to_wire(),
                        });

                        let res = connect_round(
                            &endpoint,
                            &punch,
                            primary_kind,
                            alt,
                            cert,
                            &up_offer,
                            eff_nat,
                            &up_ours,
                            #[cfg(windows)]
                            race,
                            token,
                            punch_rx,
                            alt_punch_rx,
                            arrived,
                            &debug,
                            up_hint.as_ref(),
                            None,
                        )
                        .await;
                        drop(expecting);
                        drop(offering);
                        res
                    };
                    tokio::pin!(upgrade_fut);

                    loop {
                        tokio::select! {
                            res = &mut upgrade_fut => break Some(res),
                            e = slot_closed(&primary_slot) => {
                                info!(session_id, "primary direct path closed during upgrade: {e}");
                                detach_ctrl_slot(Via::Direct, &mut primary_slot, &paths);
                                if secondary_slot.is_some() {
                                    paths.set_media(Via::DirectAlt);
                                }
                                sync_ctrl_debug(&debug, &paths, primary_slot.as_ref(), secondary_slot.as_ref());
                            }
                            e = slot_closed(&secondary_slot) => {
                                info!(session_id, "secondary direct path closed during upgrade: {e}");
                                detach_ctrl_slot(Via::DirectAlt, &mut secondary_slot, &paths);
                                if primary_slot.is_some() {
                                    paths.set_media(Via::Direct);
                                }
                                sync_ctrl_debug(&debug, &paths, primary_slot.as_ref(), secondary_slot.as_ref());
                            }
                            o = recv_newer_offer(&mut offers, last_round) => match o {
                                Some(n) => {
                                    next_offer = Some(n);
                                    break None;
                                }
                                None => {
                                    next = None;
                                    break 'connected;
                                }
                            }
                        }
                    }
                };

                let Some(conn_res) = upgrade_out else {
                    if let Some(n) = next_offer {
                        incoming_offer = n;
                        continue 'upgrade;
                    }
                    break 'upgrade;
                };

                let (cand1, cand2) = match conn_res {
                    Ok(v) => v,
                    Err(e) => {
                        debug!(
                            session_id,
                            round = up_offer.round,
                            "non-disruptive upgrade attempt did not connect: {e:#}"
                        );
                        break 'upgrade;
                    }
                };

                // The host can still be measuring the first replacement when
                // a second winner arrives. Keep one working lane for the round.
                let protected = paths.media_via();
                let had_live = primary_slot.is_some() || secondary_slot.is_some();
                let mut attached_primary_now = false;
                let mut upgraded_any = false;
                for (idx, cand) in std::iter::once(cand1).chain(cand2).enumerate() {
                    if upgraded_any && had_live {
                        close_dial_win(cand, b"standby retained");
                        continue;
                    }
                    if idx == 1 && attached_primary_now && primary_slot.is_some() && secondary_slot.is_none() {
                        tokio::time::sleep(SECONDARY_ATTACH_DELAY).await;
                    }
                    let Some(target_via) = pick_upgrade_slot(
                        protected,
                        &cand,
                        primary_slot.as_ref(),
                        secondary_slot.as_ref(),
                    ) else {
                        close_dial_win(cand, b"lost");
                        continue;
                    };
                    match open_lane(&cand.conn, session_id, SessionLane::Control).await {
                        Ok(up_send) => {
                            let old = match target_via {
                                Via::Direct => primary_slot.take(),
                                Via::DirectAlt => secondary_slot.take(),
                                Via::Relay => unreachable!(),
                            };
                            if let Some(mut old_slot) = old {
                                paths.detach_slot(target_via);
                                old_slot.tasks.clear();
                                close_dial_win(old_slot.win, b"upgraded");
                            }
                            info!(
                                session_id,
                                slot = ?target_via,
                                peer = %cand.conn.remote_address(),
                                kind = cand.kind.label(),
                                method = cand.method,
                                "direct path upgraded seamlessly"
                            );
                            let slot = attach_ctrl_slot(
                                target_via,
                                cand,
                                up_send,
                                session_id,
                                &paths,
                                &feed,
                            );
                            match target_via {
                                Via::Direct => {
                                    primary_slot = Some(slot);
                                    attached_primary_now = true;
                                }
                                Via::DirectAlt => {
                                    secondary_slot = Some(slot);
                                }
                                Via::Relay => unreachable!(),
                            }
                            upgraded_any = true;
                            sync_ctrl_debug(
                                &debug,
                                &paths,
                                primary_slot.as_ref(),
                                secondary_slot.as_ref(),
                            );
                        }
                        Err(e) => {
                            debug!(session_id, "upgrade direct lane open failed: {e:#}");
                            close_dial_win(cand, b"lanes");
                        }
                    }
                }
                let best_via = match (&primary_slot, &secondary_slot) {
                    (Some(p), Some(s2)) => {
                        if score_winner(&p.win) <= score_winner(&s2.win) {
                            Via::Direct
                        } else {
                            Via::DirectAlt
                        }
                    }
                    (Some(_), None) => Via::Direct,
                    (None, Some(_)) => Via::DirectAlt,
                    (None, None) => Via::Relay,
                };
                if best_via.is_direct() {
                    paths.set_media(best_via);
                }
                sync_ctrl_debug(
                    &debug,
                    &paths,
                    primary_slot.as_ref(),
                    secondary_slot.as_ref(),
                );
                if upgraded_any {
                    let best_slot = match best_via {
                        Via::Direct => primary_slot.as_ref(),
                        Via::DirectAlt => secondary_slot.as_ref(),
                        Via::Relay => None,
                    };
                    if let Some(best) = best_slot {
                        direct_hints.save(
                            &peer_key,
                            DirectPathHint::new(
                                best.win.kind,
                                best.win.conn.remote_address(),
                                best.win.method,
                                conn_rtt_ms(&best.win.conn),
                            ),
                        );
                    }
                }
                break 'upgrade;
            }
        }

        detach_all_slots(
            &mut primary_slot,
            &mut secondary_slot,
            &paths,
            &debug,
        );
        if next.is_none() && offers.is_closed() {
            return;
        }
    }
}

enum DelayStop {
    Ready,
    ActiveClosed(quinn::ConnectionError),
    NewOffer(DirectOffer),
    OffersClosed,
}

async fn wait_secondary_delay(
    delay: Duration,
    active_slot: &Option<ActiveSlot>,
    offers: &mut mpsc::Receiver<DirectOffer>,
    last_round: u32,
) -> DelayStop {
    tokio::select! {
        () = tokio::time::sleep(delay) => DelayStop::Ready,
        e = slot_closed(active_slot) => DelayStop::ActiveClosed(e),
        o = recv_newer_offer(offers, last_round) => match o {
            Some(up) => DelayStop::NewOffer(up),
            None => DelayStop::OffersClosed,
        }
    }
}

fn select_effective_nat<'a>(
    primary_kind: PathKind,
    primary_nat: &'a NatProfile,
    alt_kind: Option<PathKind>,
    alt_nat: Option<&'a NatProfile>,
) -> &'a NatProfile {
    if alt_kind == Some(PathKind::PhysicalBypass)
        && primary_kind != PathKind::PhysicalBypass
        && let Some(an) = alt_nat
        && an.kind != NatKind::Unknown
    {
        return an;
    }
    if primary_nat.kind != NatKind::Unknown {
        primary_nat
    } else if let Some(an) = alt_nat {
        an
    } else {
        primary_nat
    }
}

fn select_display_observed(
    primary_kind: PathKind,
    primary_nat: &NatProfile,
    alt_kind: Option<PathKind>,
    alt_nat: Option<&NatProfile>,
) -> SocketAddr {
    if alt_kind == Some(PathKind::PhysicalBypass)
        && primary_kind != PathKind::PhysicalBypass
        && let Some(an) = alt_nat
        && !bypass::is_fake_or_tun_ip(an.primary_observed.ip())
    {
        return an.primary_observed;
    }
    if !bypass::is_fake_or_tun_ip(primary_nat.primary_observed.ip()) {
        primary_nat.primary_observed
    } else if let Some(an) = alt_nat {
        an.primary_observed
    } else {
        primary_nat.primary_observed
    }
}

fn attach_ctrl_slot(
    via: Via,
    win: DialWin,
    send: quinn::SendStream,
    session_id: u64,
    paths: &Paths,
    feed: &Feed,
) -> ActiveSlot {
    let tasks = vec![
        OwnedTask(tokio::spawn(accept_direct_via(
            win.conn.clone(),
            session_id,
            feed.clone(),
            None,
            via,
        ))),
        OwnedTask(tokio::spawn(paths.attach_slot(
            via,
            win.conn.clone(),
            send,
            win.kind,
        ))),
    ];
    ActiveSlot { win, tasks }
}

fn detach_ctrl_slot(via: Via, slot: &mut Option<ActiveSlot>, paths: &Paths) {
    paths.detach_slot(via);
    if let Some(mut s) = slot.take() {
        s.tasks.clear();
        close_dial_win(s.win, b"closed");
    }
}

fn detach_all_slots(
    primary_slot: &mut Option<ActiveSlot>,
    secondary_slot: &mut Option<ActiveSlot>,
    paths: &Paths,
    debug: &Arc<Mutex<ControllerDirectState>>,
) {
    paths.detach();
    if let Some(mut p) = primary_slot.take() {
        p.tasks.clear();
        close_dial_win(p.win, b"closed");
    }
    if let Some(mut s2) = secondary_slot.take() {
        s2.tasks.clear();
        close_dial_win(s2.win, b"closed");
    }
    let mut d = debug.lock().unwrap();
    d.direct_peer_addr = None;
    d.direct_method = None;
    d.active_direct_kind = None;
    d.alt_direct_peer_addr = None;
    d.alt_direct_kind = None;
}

fn sync_ctrl_debug(
    debug: &Arc<Mutex<ControllerDirectState>>,
    paths: &Paths,
    primary: Option<&ActiveSlot>,
    secondary: Option<&ActiveSlot>,
) {
    let (active, standby) = match paths.active_direct_via() {
        Some(Via::DirectAlt) => (secondary, primary),
        _ => (primary, secondary),
    };
    let mut d = debug.lock().unwrap();
    match active {
        Some(p) => {
            d.direct_peer_addr = Some(canonical_addr(p.win.conn.remote_address()));
            d.direct_method = Some(p.win.method.to_string());
        }
        None => {
            d.direct_peer_addr = None;
            d.direct_method = None;
        }
    }
    match standby {
        Some(s2) => {
            d.alt_direct_peer_addr = Some(canonical_addr(s2.win.conn.remote_address()));
            d.alt_direct_kind = Some(s2.win.kind.label().to_string());
        }
        None => {
            d.alt_direct_peer_addr = None;
            d.alt_direct_kind = None;
        }
    }
    d.active_direct_kind = paths.active_direct_kind().map(|k| k.label().to_string());
}

async fn slot_closed(slot: &Option<ActiveSlot>) -> quinn::ConnectionError {
    match slot.as_ref() {
        Some(s) => s.win.conn.closed().await,
        None => std::future::pending().await,
    }
}

fn conn_rtt_ms(conn: &Connection) -> f64 {
    (conn.rtt().as_secs_f64() * 1000.0).max(0.1)
}

#[derive(Clone, Copy)]
struct SlotView {
    kind: PathKind,
    score_ms: f64,
    rx_bytes: u64,
    peer: SocketAddr,
}

impl SlotView {
    fn from_active(slot: &ActiveSlot) -> Self {
        Self {
            kind: slot.win.kind,
            score_ms: super::select::connection_score(&slot.win.conn),
            rx_bytes: slot.win.conn.stats().udp_rx.bytes,
            peer: canonical(slot.win.conn.remote_address()),
        }
    }

    fn from_dial(win: &DialWin) -> Self {
        Self {
            kind: win.kind,
            score_ms: super::select::connection_score(&win.conn),
            rx_bytes: win.conn.stats().udp_rx.bytes,
            peer: canonical(win.conn.remote_address()),
        }
    }
}

fn is_view_diverse(a: SlotView, b: SlotView) -> bool {
    a.kind != b.kind || !same_network_endpoint(a.peer.ip(), b.peer.ip())
}

fn pick_worse_slot_view(a: SlotView, b: SlotView) -> Via {
    if a.score_ms != b.score_ms {
        return if a.score_ms > b.score_ms { Via::Direct } else { Via::DirectAlt };
    }
    if a.rx_bytes < b.rx_bytes {
        Via::Direct
    } else {
        Via::DirectAlt
    }
}

fn pick_upgrade_slot_view(
    cand: SlotView,
    primary: Option<SlotView>,
    secondary: Option<SlotView>,
) -> Option<Via> {
    // A second QUIC connection over the same endpoint is not a standby.
    if [primary, secondary].into_iter().flatten().any(|live|
        super::recovery::duplicate(live.kind, live.peer, cand.kind, cand.peer)
    ) {
        return None;
    }
    // Compare the measured costs even for the same interface/IP. Two NAT mappings
    // on one interface can have very different routes. Keep a small churn margin.
    let improves = |old: SlotView| cand.score_ms + super::select::back_margin(cand.score_ms) < old.score_ms;
    match (primary, secondary) {
        (None, None) => Some(Via::Direct),
        (None, Some(live)) | (Some(live), None) => {
            (is_view_diverse(live, cand) || improves(live)).then_some(
                if primary.is_none() { Via::Direct } else { Via::DirectAlt }
            )
        }
        (Some(p), Some(a)) => {
            let via = pick_worse_slot_view(p, a);
            let old = if via == Via::Direct { p } else { a };
            improves(old).then_some(via)
        }
    }
}

fn protect_media(
    proposed: Via, media: Via, cand: SlotView, primary: Option<SlotView>, secondary: Option<SlotView>,
) -> Option<Via> {
    let (Some(p), Some(a)) = (primary, secondary) else { return Some(proposed); };
    if proposed != media { return Some(proposed); }
    let (other, standby) = if media == Via::Direct { (Via::DirectAlt, a) } else { (Via::Direct, p) };
    (cand.score_ms + super::select::back_margin(cand.score_ms) < standby.score_ms).then_some(other)
}

fn pick_upgrade_slot(
    media: Via,
    cand: &DialWin,
    primary: Option<&ActiveSlot>,
    secondary: Option<&ActiveSlot>,
) -> Option<Via> {
    let cand = SlotView::from_dial(cand);
    let p = primary.map(SlotView::from_active);
    let a = secondary.map(SlotView::from_active);
    let proposed = pick_upgrade_slot_view(cand, p, a)?;
    protect_media(proposed, media, cand, p, a)
}

async fn recv_newer_offer(offers: &mut mpsc::Receiver<DirectOffer>, min_round: u32) -> Option<DirectOffer> {
    loop {
        let o = offers.recv().await?;
        if o.round > min_round {
            return Some(o);
        }
    }
}

fn score_winner(win: &DialWin) -> f64 {
    super::select::connection_score(&win.conn)
}

fn exploration_complete(
    wan_done: bool,
    min_wait_done: bool,
    attempts_empty: bool,
    aux_fallbacks_empty: bool,
    aux_done: bool,
    aux_rx_closed: bool,
    spray_done: bool,
) -> bool {
    wan_done
        && min_wait_done
        && attempts_empty
        && aux_fallbacks_empty
        && aux_done
        && aux_rx_closed
        && spray_done
}

#[allow(clippy::too_many_arguments)]
fn classify_method(
    peer_addr: SocketAddr,
    role: BirthdayRole,
    ready_targets: &HashSet<SocketAddr>,
    prflx_targets: &HashSet<SocketAddr>,
    ordered: &[SocketAddr],
    seq_predicted: &HashSet<SocketAddr>,
    ctrl_nat: &NatProfile,
    ours: &[SocketAddr],
) -> &'static str {
    if ready_targets.contains(&peer_addr)
        || (matches!(role, BirthdayRole::SprayAsCone | BirthdayRole::Both)
            && peer_addr.is_ipv4()
            && (prflx_targets.contains(&peer_addr) || !ordered.contains(&peer_addr)))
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
    } else if is_global_unicast_ipv6(peer_addr.ip()) && !is_tunnel_transition_ipv6(peer_addr.ip()) {
        "ipv6_direct"
    } else if is_same_lan(peer_addr, ours) {
        "lan_direct"
    } else {
        "quic_direct"
    }
}

fn classify_reverse_method(
    peer_addr: SocketAddr,
    prflx_targets: &HashSet<SocketAddr>,
    ours: &[SocketAddr],
) -> &'static str {
    if prflx_targets.contains(&peer_addr) {
        "reverse_prflx"
    } else if is_same_lan(peer_addr, ours) {
        "reverse_lan"
    } else if is_global_unicast_ipv6(peer_addr.ip()) && !is_tunnel_transition_ipv6(peer_addr.ip()) {
        "reverse_ipv6"
    } else {
        "reverse_direct"
    }
}

fn maybe_emit_provisional(
    w: &DialWin,
    provisional_tx: &mut Option<mpsc::Sender<DialWin>>,
    provisional_id: &mut Option<usize>,
) {
    if provisional_id.is_some() || w.conn.close_reason().is_some() {
        return;
    }
    if let Some(tx) = provisional_tx.take() {
        let pwin = DialWin {
            kind: w.kind,
            conn: w.conn.clone(),
            method: w.method,
            aux_ep: w.aux_ep.clone(),
        };
        if tx.try_send(pwin).is_ok() {
            *provisional_id = Some(w.conn.stable_id());
        }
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
    #[cfg(windows)] race: v6::Race,
    token: [u8; 16],
    mut punch_rx: mpsc::Receiver<super::socket::PunchEvent>,
    mut alt_punch_rx: Option<mpsc::Receiver<super::socket::PunchEvent>>,
    mut arrived: mpsc::Receiver<(Connection, PathKind)>,
    debug: &Arc<Mutex<ControllerDirectState>>,
    hint: Option<&DirectPathHint>,
    mut provisional_tx: Option<mpsc::Sender<DialWin>>,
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
    let ordered = order_peer_candidates_with_hint(&usable_addrs, ours, hint);

    let host_kind = NatKind::from_wire(offer.nat);
    let role = select_ctrl_birthday_role(
        ctrl_nat.kind,
        host_kind,
        offer.round,
        hint.is_some_and(DirectPathHint::used_birthday)
            || super::recovery::early_birthday(
                primary_kind,
                alt.map(|a| a.kind),
                ctrl_nat.kind,
                host_kind,
            ),
    );

    let mut punch_targets = ordered.clone();
    let mut seq_predicted: HashSet<SocketAddr> = HashSet::new();
    let host_pub_v4s = distinct_public_v4_targets(&ordered, 3);
    if let NatKind::SymmetricSeq(delta) = host_kind {
        let seq_bases: Vec<SocketAddr> = if !host_pub_v4s.is_empty() {
            host_pub_v4s.iter().copied().take(2).collect()
        } else {
            ordered.iter().copied().find(|a| a.is_ipv4()).into_iter().collect()
        };
        for host_pub in seq_bases {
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
    }

    let mut known_targets: HashSet<SocketAddr> = punch_targets.iter().copied().collect();
    let mut prflx_targets: HashSet<SocketAddr> = HashSet::new();
    let mut ready_targets: HashSet<SocketAddr> = HashSet::new();
    let mut dialed: HashSet<(DialSlot, SocketAddr)> = HashSet::new();
    let mut punch_redialed: HashSet<(DialSlot, SocketAddr)> = HashSet::new();
    let mut dialed_counts = [0usize; 2];
    let mut aux_scheduled: HashSet<(DialSlot, SocketAddr)> = HashSet::new();
    let mut aux_counts = [0usize; 2];
    let report = super::recovery::DialReport::new(offer.round, "controller");
    let mut attempts: JoinSet<Result<(PathKind, Connection)>> = JoinSet::new();
    let mut aux_fallbacks: JoinSet<(DialSlot, SocketAddr)> = JoinSet::new();

    for &addr in ordered
        .iter()
        .filter(|a| is_same_lan(**a, ours) || is_hint_priority_addr(**a, ours, hint))
    {
        let prefer_alt_first = hint.is_some_and(|h| h.kind != primary_kind)
            && is_hint_priority_addr(addr, ours, hint);
        if prefer_alt_first {
            if let Some(alt_tr) = alt {
                spawn_dial(
                    &report,
                    &alt_tr.endpoint,
                    alt_tr.kind,
                    DialSlot::Alt,
                    &config,
                    addr,
                    false,
                    &mut attempts,
                    &mut dialed,
                    &mut punch_redialed,
                    &mut dialed_counts,
                );
            }
        }
        spawn_dial(
            &report,
            endpoint,
            primary_kind,
            DialSlot::Primary,
            &config,
            addr,
            false,
            &mut attempts,
            &mut dialed,
            &mut punch_redialed,
            &mut dialed_counts,
        );
        if !prefer_alt_first {
            if let Some(alt_tr) = alt {
                spawn_dial(
                    &report,
                    &alt_tr.endpoint,
                    alt_tr.kind,
                    DialSlot::Alt,
                    &config,
                    addr,
                    false,
                    &mut attempts,
                    &mut dialed,
                    &mut punch_redialed,
                    &mut dialed_counts,
                );
            }
        }
        if is_hint_priority_addr(addr, ours, hint) {
            let pkt = PunchPacket::ping(token, rand::random());
            if !(primary_kind == PathKind::PhysicalBypass && bypass::is_fake_or_tun_ip(addr.ip()))
            {
                punch.send_punch(addr, &pkt);
            }
            if let Some(alt_tr) = alt {
                if !(alt_tr.kind == PathKind::PhysicalBypass
                    && bypass::is_fake_or_tun_ip(addr.ip()))
                {
                    alt_tr.punch.send_punch(addr, &pkt);
                }
            }
        }
    }

    let (birthday_punch, birthday_kind) = alt
        .filter(|a| a.kind == PathKind::PhysicalBypass)
        .map(|a| (&a.punch, a.kind))
        .unwrap_or((punch, primary_kind));

    let should_spray =
        matches!(role, BirthdayRole::SprayAsCone | BirthdayRole::Both) && !host_pub_v4s.is_empty();
    let should_probe = matches!(role, BirthdayRole::ProbeAsSymmetric | BirthdayRole::Both)
        && !host_pub_v4s.is_empty();

    let spray_targets: Vec<(IpAddr, HashSet<u16>, Vec<u16>)> = if should_spray {
        host_pub_v4s
            .iter()
            .map(|host_pub| {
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
                (host_pub.ip(), avoid, peer_hint_ports)
            })
            .collect()
    } else {
        Vec::new()
    };

    let spray_task = async {
        if should_spray {
            spray_ports(birthday_punch, &spray_targets, token).await;
            tokio::time::sleep(SPRAY_SETTLE_WAIT).await;
        }
    };

    let (aux_tx, mut aux_rx) = mpsc::channel::<(Connection, Endpoint)>(16);
    let aux_tx = if should_probe {
        Some(aux_tx)
    } else {
        drop(aux_tx);
        None
    };
    let aux_probe_task = async {
        if let Some(tx) = aux_tx {
            controller_probe(
                birthday_punch,
                &host_pub_v4s,
                token,
                cert,
                offer.cert,
                CONNECT_TIMEOUT,
                tx,
            )
            .await;
        }
    };

    tokio::pin!(spray_task);
    tokio::pin!(aux_probe_task);

    let wan_grace = tokio::time::sleep(WAN_CONNECT_GRACE);
    tokio::pin!(wan_grace);
    let mut wan_done = false;

    let min_explore_wait = tokio::time::sleep(MIN_EXPLORE_WAIT);
    tokio::pin!(min_explore_wait);
    let mut min_wait_done = false;

    let next_punch = tokio::time::sleep(Duration::ZERO);
    tokio::pin!(next_punch);
    let mut punch_iter = 0usize;
    let mut spray_done = !should_spray;
    let mut aux_done = !should_probe;
    let mut aux_rx_closed = !should_probe;
    let mut arrived_open = true;

    let send_punch_to = |p: &Punch, kind: PathKind, addr: SocketAddr, pkt: &PunchPacket| {
        if kind == PathKind::PhysicalBypass && bypass::is_fake_or_tun_ip(addr.ip()) {
            return;
        }
        p.send_punch(addr, pkt);
    };

    let mut winners: Vec<DialWin> = Vec::new();
    let mut provisional_id: Option<usize> = None;

    let timed_out = tokio::time::timeout(CONNECT_TIMEOUT, async {
        loop {
            tokio::select! {
                () = &mut spray_task, if !spray_done => {
                    spray_done = true;
                }
                () = &mut aux_probe_task, if !aux_done => {
                    aux_done = true;
                }
                aux_res = aux_rx.recv(), if !aux_rx_closed => {
                    match aux_res {
                        Some((conn, aux_ep)) => {
                            let win = DialWin {
                                kind: birthday_kind,
                                conn,
                                method: "birthday_ctrl",
                                aux_ep: Some(aux_ep),
                            };
                            maybe_emit_provisional(&win, &mut provisional_tx, &mut provisional_id);
                            winners.push(win);
                        }
                        None => {
                            aux_rx_closed = true;
                        }
                    }
                }
                () = &mut min_explore_wait, if !min_wait_done => {
                    min_wait_done = true;
                }
                () = &mut wan_grace, if !wan_done => {
                    wan_done = true;
                    #[cfg(windows)]
                    for (ep, _) in &race.lanes {
                        for &addr in &race.peers {
                            start_handshake(&report, ep, PathKind::PhysicalBypass, &config, addr, &mut attempts);
                        }
                    }
                    for &addr in &punch_targets {
                        spawn_dial(
                            &report,
                            endpoint,
                            primary_kind,
                            DialSlot::Primary,
                            &config,
                            addr,
                            false,
                            &mut attempts,
                            &mut dialed,
                            &mut punch_redialed,
                            &mut dialed_counts,
                        );
                        if let Some(alt_tr) = alt {
                            spawn_dial(
                                &report,
                                &alt_tr.endpoint,
                                alt_tr.kind,
                                DialSlot::Alt,
                                &config,
                                addr,
                                false,
                                &mut attempts,
                                &mut dialed,
                                &mut punch_redialed,
                                &mut dialed_counts,
                            );
                        }
                    }
                }
                () = &mut next_punch => {
                    for &addr in &punch_targets {
                        let pkt = PunchPacket::ping(token, rand::random());
                        send_punch_to(punch, primary_kind, addr, &pkt);
                        if let Some(alt_tr) = alt {
                            send_punch_to(&alt_tr.punch, alt_tr.kind, addr, &pkt);
                        }
                    }
                    #[cfg(windows)]
                    for (_, sender) in &race.lanes {
                        for &addr in &race.peers {
                            sender.send_punch(addr, &PunchPacket::ping(token, rand::random()));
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
                        if let Some(alt_tr) = alt {
                            let ping = PunchPacket::ping(token, rand::random());
                            send_punch_to(&alt_tr.punch, alt_tr.kind, from, &ping);
                        }
                    }
                    match ev.pkt.kind {
                        PunchKind::Ping => {
                            let pong = PunchPacket::pong(token, ev.pkt.nonce, from);
                            punch.send_punch(from, &pong);
                            spawn_dial(
                                &report,
                                endpoint,
                                primary_kind,
                                DialSlot::Primary,
                                &config,
                                from,
                                true,
                                &mut attempts,
                                &mut dialed,
                                &mut punch_redialed,
                                &mut dialed_counts,
                            );
                        }
                        PunchKind::Pong | PunchKind::Ready => {
                            if ev.pkt.kind == PunchKind::Ready {
                                ready_targets.insert(from);
                            }
                            spawn_dial(
                                &report,
                                endpoint,
                                primary_kind,
                                DialSlot::Primary,
                                &config,
                                from,
                                true,
                                &mut attempts,
                                &mut dialed,
                                &mut punch_redialed,
                                &mut dialed_counts,
                            );
                        }
                        PunchKind::AuxPing => {
                            let pong = PunchPacket::pong(token, ev.pkt.nonce, from);
                            punch.send_punch(from, &pong);
                            if !dialed.contains(&(DialSlot::Primary, from))
                                && aux_counts[0] < MAX_DIALS_PER_SLOT
                                && aux_scheduled.insert((DialSlot::Primary, from))
                            {
                                aux_counts[0] += 1;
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
                        let ping = PunchPacket::ping(token, rand::random());
                        send_punch_to(punch, primary_kind, from, &ping);
                    }
                    if let Some(alt_tr) = alt {
                        match ev.pkt.kind {
                            PunchKind::Ping => {
                                let pong = PunchPacket::pong(token, ev.pkt.nonce, from);
                                alt_tr.punch.send_punch(from, &pong);
                                spawn_dial(
                                    &report,
                                    &alt_tr.endpoint,
                                    alt_tr.kind,
                                    DialSlot::Alt,
                                    &config,
                                    from,
                                    true,
                                    &mut attempts,
                                    &mut dialed,
                                    &mut punch_redialed,
                                    &mut dialed_counts,
                                );
                            }
                            PunchKind::Pong | PunchKind::Ready => {
                                if ev.pkt.kind == PunchKind::Ready {
                                    ready_targets.insert(from);
                                }
                                spawn_dial(
                                    &report,
                                    &alt_tr.endpoint,
                                    alt_tr.kind,
                                    DialSlot::Alt,
                                    &config,
                                    from,
                                    true,
                                    &mut attempts,
                                    &mut dialed,
                                    &mut punch_redialed,
                                    &mut dialed_counts,
                                );
                            }
                            PunchKind::AuxPing => {
                                let pong = PunchPacket::pong(token, ev.pkt.nonce, from);
                                alt_tr.punch.send_punch(from, &pong);
                                if !dialed.contains(&(DialSlot::Alt, from))
                                    && aux_counts[1] < MAX_DIALS_PER_SLOT
                                    && aux_scheduled.insert((DialSlot::Alt, from))
                                {
                                    aux_counts[1] += 1;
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
                                    &report,
                                    endpoint,
                                    primary_kind,
                                    DialSlot::Primary,
                                    &config,
                                    addr,
                                    false,
                                    &mut attempts,
                                    &mut dialed,
                                    &mut punch_redialed,
                                    &mut dialed_counts,
                                );
                            }
                            DialSlot::Alt => {
                                if let Some(alt_tr) = alt {
                                    spawn_dial(
                                        &report,
                                        &alt_tr.endpoint,
                                        alt_tr.kind,
                                        DialSlot::Alt,
                                        &config,
                                        addr,
                                        false,
                                        &mut attempts,
                                        &mut dialed,
                                        &mut punch_redialed,
                                        &mut dialed_counts,
                                    );
                                }
                            }
                        }
                    }
                }
                inc = arrived.recv(), if arrived_open => {
                    let Some((conn, kind)) = inc else {
                        arrived_open = false;
                        continue;
                    };
                    let peer_addr = canonical(conn.remote_address());
                    let method = classify_reverse_method(peer_addr, &prflx_targets, ours);
                    let win = DialWin {
                        kind,
                        conn,
                        method,
                        aux_ep: None,
                    };
                    maybe_emit_provisional(&win, &mut provisional_tx, &mut provisional_id);
                    winners.push(win);
                }
                Some(done) = attempts.join_next(), if !attempts.is_empty() => {
                    if let Ok(Ok((kind, conn))) = done {
                        let peer_addr = canonical(conn.remote_address());
                        let method = classify_method(
                            peer_addr,
                            role,
                            &ready_targets,
                            &prflx_targets,
                            &ordered,
                            &seq_predicted,
                            ctrl_nat,
                            ours,
                        );
                        let win = DialWin {
                            kind,
                            conn,
                            method,
                            aux_ep: None,
                        };
                        maybe_emit_provisional(&win, &mut provisional_tx, &mut provisional_id);
                        winners.push(win);
                    }
                }
            }
            if exploration_complete(
                wan_done,
                min_wait_done,
                attempts.is_empty(),
                aux_fallbacks.is_empty(),
                aux_done,
                aux_rx_closed,
                spray_done,
            ) {
                break;
            }
        }
    })
    .await
    .is_err();

    drop(provisional_tx.take());

    while let Some(res) = attempts.try_join_next() {
        if let Ok(Ok((kind, conn))) = res {
            let peer_addr = canonical(conn.remote_address());
            let method = classify_method(
                peer_addr,
                role,
                &ready_targets,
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
        }
    }
    attempts.abort_all();
    while let Ok((conn, kind)) = arrived.try_recv() {
        let peer_addr = canonical(conn.remote_address());
        let method = classify_reverse_method(peer_addr, &prflx_targets, ours);
        winners.push(DialWin {
            kind,
            conn,
            method,
            aux_ep: None,
        });
    }
    while let Ok((conn, aux_ep)) = aux_rx.try_recv() {
        winners.push(DialWin {
            kind: birthday_kind,
            conn,
            method: "birthday_ctrl",
            aux_ep: Some(aux_ep),
        });
    }

    let mut live_winners = Vec::with_capacity(winners.len());
    for w in winners {
        if w.conn.close_reason().is_some() {
            if Some(w.conn.stable_id()) == provisional_id {
                drop(w);
            } else {
                close_dial_win(w, b"lost");
            }
        } else {
            live_winners.push(w);
        }
    }
    let mut winners = live_winners;

    if winners.is_empty() {
        return Err(anyhow::anyhow!("timed out connecting the direct path"));
    }

    winners.sort_by(|a, b| {
        score_winner(a)
            .total_cmp(&score_winner(b))
            .then_with(|| {
                (b.kind == PathKind::PhysicalBypass).cmp(&(a.kind == PathKind::PhysicalBypass))
            })
    });

    let summary: Vec<String> = winners
        .iter()
        .map(|w| {
            let st = w.conn.stats().path;
            let rtt_ms = st.rtt.as_secs_f64() * 1000.0;
            format!(
                "{}({}) via {} rtt={:.1}ms loss={}/{} score={:.1}",
                w.kind.label(),
                canonical(w.conn.remote_address()),
                w.method,
                rtt_ms,
                st.lost_packets,
                st.sent_packets,
                score_winner(w),
            )
        })
        .collect();
    info!(
        round = offer.round,
        candidates = winners.len(),
        timed_out,
        ?summary,
        "compared all direct path candidates"
    );

    let mut rest: Vec<DialWin> = winners.into_iter().collect();
    // Don't attach the provisional socket twice when a later handshake to
    // the very same peer happens to measure slightly faster.
    if let Some(i) = rest.iter().position(|w| {
        Some(w.conn.stable_id()) == provisional_id &&
            super::recovery::duplicate(w.kind, w.conn.remote_address(), rest[0].kind, rest[0].conn.remote_address())
    }) {
        rest.swap(0, i);
    }
    let primary = rest.remove(0);
    let rest_meta: Vec<(PathKind, SocketAddr)> = rest
        .iter()
        .map(|w| (w.kind, w.conn.remote_address()))
        .collect();
    let secondary = select_secondary_pos(primary.kind, primary.conn.remote_address(), &rest_meta)
        .map(|pos| rest.remove(pos));
    info!(
        selected = primary.kind.label(), peer = %primary.conn.remote_address(),
        standby = ?secondary.as_ref().map(|w| (w.kind.label(), w.conn.remote_address())),
        discarded = rest.len(), "selected lowest direct score and diverse standby"
    );
    for w in rest {
        if Some(w.conn.stable_id()) == provisional_id {
            drop(w);
        } else {
            close_dial_win(w, b"lost");
        }
    }

    Ok((primary, secondary))
}

fn select_secondary_pos(
    primary_kind: PathKind,
    primary_remote: SocketAddr,
    rest: &[(PathKind, SocketAddr)],
) -> Option<usize> {
    let primary_remote = canonical(primary_remote);
    let diverse = |k: PathKind, addr: SocketAddr| {
        k != primary_kind || !same_network_endpoint(canonical(addr).ip(), primary_remote.ip())
    };
    // A different local interface may still terminate at the same proxy IP.
    // Prefer an independent peer network, preserving score order within it.
    rest.iter()
        .position(|&(_, addr)| !same_network_endpoint(canonical(addr).ip(), primary_remote.ip()))
        .or_else(|| rest.iter().position(|&(k, addr)| diverse(k, addr) && canonical(addr) != primary_remote))
        .or_else(|| rest.iter().position(|&(k, addr)| diverse(k, addr)))
}

#[allow(clippy::too_many_arguments)]
fn spawn_dial(
    report: &Arc<super::recovery::DialReport>,
    endpoint: &Endpoint,
    kind: PathKind,
    slot: DialSlot,
    config: &quinn::ClientConfig,
    addr: SocketAddr,
    allow_punch_redial: bool,
    attempts: &mut JoinSet<Result<(PathKind, Connection)>>,
    dialed: &mut HashSet<(DialSlot, SocketAddr)>,
    punch_redialed: &mut HashSet<(DialSlot, SocketAddr)>,
    dialed_counts: &mut [usize; 2],
) {
    let addr = canonical(addr);
    if kind == PathKind::PhysicalBypass && bypass::is_fake_or_tun_ip(addr.ip()) {
        return;
    }
    let Ok(local) = endpoint.local_addr() else {
        return;
    };
    if addr.port() == 0 || (addr.is_ipv6() && local.is_ipv4()) {
        return;
    }
    let slot_idx = match slot {
        DialSlot::Primary => 0,
        DialSlot::Alt => 1,
    };
    if dialed.contains(&(slot, addr)) {
        if !allow_punch_redial
            || punch_redialed.len() >= MAX_DIALS_PER_SLOT * 2
            || !punch_redialed.insert((slot, addr))
        {
            return;
        }
    } else {
        if dialed_counts[slot_idx] >= MAX_DIALS_PER_SLOT {
            return;
        }
        dialed.insert((slot, addr));
        dialed_counts[slot_idx] += 1;
    }

    start_handshake(report, endpoint, kind, config, addr, attempts);
}

fn start_handshake(
    report: &Arc<super::recovery::DialReport>, endpoint: &Endpoint, kind: PathKind,
    config: &quinn::ClientConfig, addr: SocketAddr,
    attempts: &mut JoinSet<Result<(PathKind, Connection)>>,
) {
    let attempt = report.attempt(kind, addr);
    let bound = endpoint.local_addr().ok();
    match endpoint.connect_with(config.clone(), addr, SERVER_NAME) {
        Ok(connecting) => {
            attempts.spawn(async move {
                match tokio::time::timeout(DIAL_ATTEMPT_TIMEOUT, connecting).await {
                    Ok(Ok(conn)) => {
                        if let Some(a) = attempt { a.finish(Ok(())); }
                        if kind == PathKind::PhysicalBypass {
                            tracing::info!(%addr, ?bound, local = ?conn.local_ip(), rtt_ms = conn.rtt().as_secs_f64() * 1000.0,
                                "controller physical QUIC handshake completed");
                        }
                        Ok((kind, conn))
                    }
                    Ok(Err(e)) => {
                        if let Some(a) = attempt { a.finish(Err(Some(e.to_string()))); }
                        debug!(%addr, kind = kind.label(), "direct QUIC dial failed: {e:#}");
                        Err(e.into())
                    }
                    Err(_) => {
                        if let Some(a) = attempt { a.finish(Err(None)); }
                        debug!(%addr, kind = kind.label(), "direct QUIC dial timed out");
                        Err(anyhow::anyhow!("dial attempt timed out"))
                    }
                }
            });
        }
        Err(e) => {
            if let Some(a) = attempt { a.finish(Err(Some(e.to_string()))); }
            debug!(%addr, kind = kind.label(), "skipping unusable direct candidate: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn exploration_never_terminates_early_while_any_probe_or_attempt_is_in_flight() {
        assert!(!exploration_complete(
            false, true, true, true, true, true, true
        ));
        assert!(!exploration_complete(
            true, false, true, true, true, true, true
        ));
        assert!(!exploration_complete(
            true, true, false, true, true, true, true
        ));
        assert!(!exploration_complete(
            true, true, true, false, true, true, true
        ));
        assert!(!exploration_complete(
            true, true, true, true, false, true, true
        ));
        assert!(!exploration_complete(
            true, true, true, true, true, false, true
        ));
        assert!(!exploration_complete(
            true, true, true, true, true, true, false
        ));
        assert!(exploration_complete(true, true, true, true, true, true, true));
    }

    #[test]
    fn birthday_role_runs_both_polarities_for_unknown_nat_on_round_two() {
        assert_eq!(
            select_ctrl_birthday_role(NatKind::Unknown, NatKind::Unknown, 1, false),
            BirthdayRole::None
        );
        assert_eq!(
            select_ctrl_birthday_role(NatKind::Unknown, NatKind::Unknown, 1, true),
            BirthdayRole::Both
        );
        assert_eq!(
            select_ctrl_birthday_role(NatKind::Cone, NatKind::Unknown, 1, true),
            BirthdayRole::SprayAsCone
        );
        assert_eq!(
            select_ctrl_birthday_role(NatKind::Unknown, NatKind::Unknown, 2, false),
            BirthdayRole::Both
        );
        assert_eq!(
            select_ctrl_birthday_role(NatKind::Cone, NatKind::Unknown, 2, false),
            BirthdayRole::SprayAsCone
        );
        assert_eq!(
            select_ctrl_birthday_role(NatKind::Unknown, NatKind::Cone, 2, false),
            BirthdayRole::ProbeAsSymmetric
        );
    }

    #[test]
    fn upgrade_accepts_faster_same_network_and_rejects_slow_bypass() {
        let system = SlotView {
            kind: PathKind::System,
            score_ms: 32.0,
            rx_bytes: 100,
            peer: "192.0.2.1:45797".parse().unwrap(),
        };
        let faster = SlotView { score_ms: 15.0, ..system };
        let slow = SlotView { kind: PathKind::PhysicalBypass, score_ms: 400.0, ..system };
        assert_eq!(pick_upgrade_slot_view(faster, Some(system), None), None);
        assert_eq!(pick_upgrade_slot_view(faster, None, Some(system)), None);
        let mapped = SlotView { peer: "[::ffff:192.0.2.1]:45797".parse().unwrap(), ..faster };
        assert_eq!(pick_upgrade_slot_view(mapped, Some(system), Some(slow)), None);
        let other = SlotView { peer: "192.0.2.1:45798".parse().unwrap(), ..faster };
        assert_eq!(pick_upgrade_slot_view(other, Some(system), None), Some(Via::DirectAlt));
        assert_eq!(pick_upgrade_slot_view(slow, Some(system), Some(faster)), None);
    }

    #[test]
    fn pick_upgrade_slot_replaces_slow_cross_paired_bypass_and_keeps_system_standby() {
        let sys_slot = SlotView {
            kind: PathKind::System,
            score_ms: 289.0,
            rx_bytes: 50_000,
            peer: (Ipv4Addr::new(116, 207, 111, 111), 4433).into(),
        };
        let slow_bypass_slot = SlotView {
            kind: PathKind::PhysicalBypass,
            score_ms: 707.0,
            rx_bytes: 1_000,
            peer: (Ipv4Addr::new(111, 91, 17, 91), 4433).into(),
        };
        assert_eq!(
            pick_worse_slot_view(sys_slot, slow_bypass_slot),
            Via::DirectAlt
        );

        let fast_bypass = SlotView {
            kind: PathKind::PhysicalBypass,
            score_ms: 15.0,
            rx_bytes: 0,
            peer: (Ipv4Addr::new(116, 207, 111, 111), 4433).into(),
        };
        assert_eq!(
            pick_upgrade_slot_view(fast_bypass, Some(sys_slot), Some(slow_bypass_slot)),
            Some(Via::DirectAlt)
        );
        assert_eq!(
            pick_upgrade_slot_view(fast_bypass, Some(slow_bypass_slot), Some(sys_slot)),
            Some(Via::Direct)
        );

        let redundant_slow_bypass = SlotView {
            kind: PathKind::PhysicalBypass,
            score_ms: 700.0,
            rx_bytes: 0,
            peer: (Ipv4Addr::new(111, 91, 17, 91), 4433).into(),
        };
        assert_eq!(
            pick_upgrade_slot_view(redundant_slow_bypass, Some(sys_slot), Some(fast_bypass)),
            None
        );
    }

    #[test]
    fn preserve_live_media_when_both_slots_are_full() {
        let p = SlotView { kind: PathKind::PhysicalBypass, score_ms: 230.0, rx_bytes: 900,
            peer: "192.0.2.1:4433".parse().unwrap() };
        let a = SlotView { kind: PathKind::System, score_ms: 220.0, ..p };
        let fast = SlotView { score_ms: 5.0, ..p };
        assert_eq!(protect_media(Via::Direct, Via::Direct, fast, Some(p), Some(a)), Some(Via::DirectAlt));
        assert_eq!(protect_media(Via::Direct, Via::Direct, a, Some(p), Some(fast)), None);
        assert_eq!(protect_media(Via::DirectAlt, Via::DirectAlt, fast, Some(a), Some(p)), Some(Via::Direct));
    }

    #[test]
    fn standby_prefers_another_exit_over_another_port() {
        let peer = "192.0.2.1:4433".parse().unwrap();
        let others = [(PathKind::System, "192.0.2.1:4434".parse().unwrap()),
                      (PathKind::PhysicalBypass, "[240e::1]:4433".parse().unwrap())];
        assert_eq!(select_secondary_pos(PathKind::PhysicalBypass, peer, &others), Some(1));
    }

    #[test]
    fn select_secondary_pos_prefers_peer_disjoint_standby_over_same_remote_socket() {
        let host_alt: SocketAddr = "203.0.113.10:10002".parse().unwrap();
        let host_sys: SocketAddr = "203.0.113.10:10001".parse().unwrap();

        let rest = vec![
            (PathKind::PhysicalBypass, host_sys),
            (PathKind::System, host_alt),
            (PathKind::System, host_sys),
        ];
        assert_eq!(
            select_secondary_pos(PathKind::PhysicalBypass, host_alt, &rest),
            Some(2)
        );

        let fallback_only = vec![
            (PathKind::PhysicalBypass, host_sys),
            (PathKind::System, host_alt),
        ];
        assert_eq!(
            select_secondary_pos(PathKind::PhysicalBypass, host_alt, &fallback_only),
            Some(1)
        );
    }
}
