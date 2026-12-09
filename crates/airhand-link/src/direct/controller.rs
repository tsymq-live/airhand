use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_proto::SessionLane;
use airhand_proto::session::{
    DIRECT_CAP_BIDIR, DIRECT_CAP_BIRTHDAY, DIRECT_CAP_DISCO, DirectOffer,
};
use anyhow::{Context, Result};
use quinn::{Connection, Endpoint};
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use super::birthday::{controller_probe, spray_ports};
use super::nat::{NatKind, NatProfile, probe_nat};
use super::portmap::PortMapper;
use super::punch::{
    LEGACY_PUNCH, PunchKind, PunchPacket, derive_token, sequential_ports,
};
use super::tls::{self, Cert, SERVER_NAME, client_config};
use super::{
    NetworkBucket, Paths, Punch, candidates, canonical, is_global_unicast_ipv6,
    is_local_or_private, is_routable_public_ipv4, is_same_lan, is_tunnel_transition_ipv6,
    merge_candidates, network_bucket, order_peer_candidates, same_network_endpoint, usable,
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
const BYPASS_WAIT_GRACE: Duration = Duration::from_millis(2500);
const SLOW_WINNER_RACE_GRACE: Duration = Duration::from_millis(1500);
const SLOW_WINNER_RTT_MS: f64 = 120.0;
const AUX_PING_FALLBACK_DELAY: Duration = Duration::from_millis(150);
const FAST_PUNCH_EVERY: Duration = Duration::from_millis(80);
const FAST_PUNCHES: usize = 8;
const SLOW_PUNCH_EVERY: Duration = Duration::from_millis(250);
const MAX_SEQ_TARGETS: usize = 16;
const SECONDARY_ATTACH_DELAY: Duration = Duration::from_millis(80);
const MAX_ARRIVING: usize = 24;
const EXPECT_QUEUE: usize = 8;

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
        hub,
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

        let effective_nat = select_effective_nat(&primary_nat, alt_nat.as_ref());
        let display_observed = select_display_observed(&primary_nat, alt_nat.as_ref());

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
        let offering = hub.offering();
        let (arrived, expecting) = hub.expect(offer.cert);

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
            nat: Some(effective_nat.to_wire(true, true)),
        });

        let conn_res = tokio::select! {
            c = connect_round(
                &endpoint,
                &punch,
                primary_kind,
                alt.as_ref(),
                cert,
                &offer,
                effective_nat,
                &ours,
                token,
                punch_rx,
                alt_punch_rx,
                arrived,
                &debug,
            ) => c,
            o = recv_newer_offer(&mut offers, last_round) => {
                drop(expecting);
                drop(offering);
                next = o;
                if next.is_none() { return; }
                continue;
            }
        };
        drop(expecting);
        drop(offering);
        drop(_punch_guard);
        drop(_alt_punch_guard);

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
                close_dial_win(primary, b"lanes");
                if let Some(sec) = secondary.take() {
                    match open_lane(&sec.conn, session_id, SessionLane::Control).await {
                        Ok(s2) => {
                            primary = sec;
                            s2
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
        };

        info!(
            session_id,
            peer = %primary.conn.remote_address(),
            kind = primary.kind.label(),
            method = primary.method,
            "direct path established"
        );

        let mut primary_slot = Some(attach_ctrl_slot(
            Via::Direct,
            primary,
            send,
            session_id,
            &paths,
            &feed,
        ));
        let mut secondary_slot: Option<ActiveSlot> = None;
        sync_ctrl_debug(
            &debug,
            &paths,
            primary_slot.as_ref(),
            secondary_slot.as_ref(),
        );

        let mut pending_upgrade: Option<DirectOffer> = None;
        if let Some(sec) = secondary.take() {
            let mut aborted_legacy = false;
            tokio::select! {
                () = tokio::time::sleep(SECONDARY_ATTACH_DELAY) => {}
                e = slot_closed(&primary_slot) => {
                    info!(session_id, "primary direct path closed before secondary attach: {e}");
                    detach_ctrl_slot(Via::Direct, &mut primary_slot, &paths);
                    sync_ctrl_debug(&debug, &paths, primary_slot.as_ref(), secondary_slot.as_ref());
                }
                o = recv_newer_offer(&mut offers, last_round) => {
                    match o {
                        Some(up) if is_host_bidir(&up) => {
                            pending_upgrade = Some(up);
                        }
                        other => {
                            next = other;
                            aborted_legacy = true;
                        }
                    }
                }
            }
            if aborted_legacy {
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
                        peer = %sec.conn.remote_address(),
                        kind = sec.kind.label(),
                        method = sec.method,
                        "secondary direct path attached (hot standby)"
                    );
                    secondary_slot = Some(attach_ctrl_slot(
                        Via::DirectAlt,
                        sec,
                        sec_send,
                        session_id,
                        &paths,
                        &feed,
                    ));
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

        'connected: while primary_slot.is_some() || secondary_slot.is_some() {
            let mut incoming_offer = match pending_upgrade.take() {
                Some(up) => up,
                None => tokio::select! {
                    e = slot_closed(&primary_slot) => {
                        info!(session_id, "primary direct path closed: {e}");
                        detach_ctrl_slot(Via::Direct, &mut primary_slot, &paths);
                        sync_ctrl_debug(&debug, &paths, primary_slot.as_ref(), secondary_slot.as_ref());
                        continue;
                    }
                    e = slot_closed(&secondary_slot) => {
                        info!(session_id, "secondary direct path closed: {e}");
                        detach_ctrl_slot(Via::DirectAlt, &mut secondary_slot, &paths);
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

            if !is_host_bidir(&incoming_offer) {
                next = Some(incoming_offer);
                break 'connected;
            }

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
                                    sync_ctrl_debug(&debug, &paths, primary_slot.as_ref(), secondary_slot.as_ref());
                                }
                                e = slot_closed(&secondary_slot) => {
                                    info!(session_id, "secondary direct path closed: {e}");
                                    detach_ctrl_slot(Via::DirectAlt, &mut secondary_slot, &paths);
                                    sync_ctrl_debug(&debug, &paths, primary_slot.as_ref(), secondary_slot.as_ref());
                                }
                                o = recv_newer_offer(&mut offers, last_round) => match o {
                                    Some(n) if is_host_bidir(&n) => {
                                        incoming_offer = n;
                                        continue 'upgrade;
                                    }
                                    other => {
                                        next = other;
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

                let mut next_bidir_offer: Option<DirectOffer> = None;
                let conn_res = {
                    let upgrade_fut = async {
                        let (p_nat, a_nat, up_ours) = gather_ctrl_nat_and_candidates(
                            &endpoint,
                            &punch,
                            primary_kind,
                            alt.as_ref(),
                            paths.relay(),
                            &reflectors,
                            &bypass_reflectors,
                            &portmap,
                            observed,
                            up_offer.round,
                        )
                        .await;
                        let eff_nat = select_effective_nat(&p_nat, a_nat.as_ref());
                        let disp_obs = select_display_observed(&p_nat, a_nat.as_ref());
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

                        let token =
                            derive_token(&up_offer.cert, &cert.fingerprint, up_offer.round);
                        let (punch_rx, _punch_guard) = punch.register(token);
                        let (alt_punch_rx, _alt_punch_guard) = match alt.as_ref() {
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
                            nat: Some(eff_nat.to_wire(true, true)),
                        });

                        let res = connect_round(
                            &endpoint,
                            &punch,
                            primary_kind,
                            alt.as_ref(),
                            cert,
                            &up_offer,
                            eff_nat,
                            &up_ours,
                            token,
                            punch_rx,
                            alt_punch_rx,
                            arrived,
                            &debug,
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
                                sync_ctrl_debug(&debug, &paths, primary_slot.as_ref(), secondary_slot.as_ref());
                            }
                            e = slot_closed(&secondary_slot) => {
                                info!(session_id, "secondary direct path closed during upgrade: {e}");
                                detach_ctrl_slot(Via::DirectAlt, &mut secondary_slot, &paths);
                                sync_ctrl_debug(&debug, &paths, primary_slot.as_ref(), secondary_slot.as_ref());
                            }
                            o = recv_newer_offer(&mut offers, last_round) => match o {
                                Some(n) if is_host_bidir(&n) => {
                                    next_bidir_offer = Some(n);
                                    break None;
                                }
                                other => {
                                    next = other;
                                    break 'connected;
                                }
                            }
                        }
                    }
                };

                let Some(conn_res) = conn_res else {
                    if let Some(n) = next_bidir_offer {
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

                let mut attached_primary_now = false;
                for (idx, cand) in std::iter::once(cand1).chain(cand2).enumerate() {
                    if idx == 1 && attached_primary_now && primary_slot.is_some() && secondary_slot.is_none() {
                        tokio::time::sleep(SECONDARY_ATTACH_DELAY).await;
                    }
                    let Some(target_via) = pick_upgrade_slot(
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

fn is_host_bidir(offer: &DirectOffer) -> bool {
    offer
        .nat
        .as_ref()
        .is_some_and(|n| (n.caps & DIRECT_CAP_BIDIR) != 0)
}

fn select_effective_nat<'a>(primary_nat: &'a NatProfile, alt_nat: Option<&'a NatProfile>) -> &'a NatProfile {
    if primary_nat.kind != NatKind::Unknown {
        primary_nat
    } else if let Some(an) = alt_nat {
        an
    } else {
        primary_nat
    }
}

fn select_display_observed(primary_nat: &NatProfile, alt_nat: Option<&NatProfile>) -> SocketAddr {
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
    let mut d = debug.lock().unwrap();
    match primary {
        Some(p) => {
            d.direct_peer_addr = Some(canonical_addr(p.win.conn.remote_address()));
            d.direct_method = Some(p.win.method.to_string());
        }
        None => {
            d.direct_peer_addr = None;
            d.direct_method = None;
        }
    }
    match secondary {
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

fn pick_worse_slot(a: &ActiveSlot, b: &ActiveSlot) -> Via {
    let a_bypass = a.win.kind == PathKind::PhysicalBypass;
    let b_bypass = b.win.kind == PathKind::PhysicalBypass;
    if a_bypass != b_bypass {
        return if a_bypass {
            Via::DirectAlt
        } else {
            Via::Direct
        };
    }
    let a_rtt = a.win.conn.rtt().as_secs_f64() * 1000.0;
    let b_rtt = b.win.conn.rtt().as_secs_f64() * 1000.0;
    if (a_rtt - b_rtt).abs() > 15.0 {
        return if a_rtt > b_rtt {
            Via::Direct
        } else {
            Via::DirectAlt
        };
    }
    let a_rx = a.win.conn.stats().udp_rx.bytes;
    let b_rx = b.win.conn.stats().udp_rx.bytes;
    if a_rx < b_rx {
        Via::Direct
    } else {
        Via::DirectAlt
    }
}

fn pick_upgrade_slot(
    cand: &DialWin,
    primary: Option<&ActiveSlot>,
    secondary: Option<&ActiveSlot>,
) -> Option<Via> {
    let cand_rtt = (cand.conn.rtt().as_secs_f64() * 1000.0).max(0.1);
    match (primary, secondary) {
        (None, None) => Some(Via::Direct),
        (None, Some(live)) | (Some(live), None) => {
            let empty_via = if primary.is_none() {
                Via::Direct
            } else {
                Via::DirectAlt
            };
            let live_rtt = (live.win.conn.rtt().as_secs_f64() * 1000.0).max(0.1);
            let upgrades_to_bypass =
                cand.kind == PathKind::PhysicalBypass && live.win.kind != PathKind::PhysicalBypass;
            let diverse = is_path_diverse(&live.win, cand);
            let faster = cand_rtt + 25.0 < live_rtt && cand_rtt < live_rtt * 0.75;
            if upgrades_to_bypass || diverse || faster {
                Some(empty_via)
            } else {
                None
            }
        }
        (Some(p), Some(s2)) => {
            let evict_via = pick_worse_slot(p, s2);
            let (evict, kept) = match evict_via {
                Via::Direct => (p, s2),
                Via::DirectAlt => (s2, p),
                Via::Relay => unreachable!(),
            };
            let evict_rtt = (evict.win.conn.rtt().as_secs_f64() * 1000.0).max(0.1);
            let both_non_bypass = p.win.kind != PathKind::PhysicalBypass
                && s2.win.kind != PathKind::PhysicalBypass;
            let bypass_upgrade = cand.kind == PathKind::PhysicalBypass && both_non_bypass;
            let faster_diverse = cand_rtt + 25.0 < evict_rtt
                && cand_rtt < evict_rtt * 0.75
                && is_path_diverse(&kept.win, cand);
            if bypass_upgrade || faster_diverse {
                Some(evict_via)
            } else {
                None
            }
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
        bonus += 30.0;
    }
    rtt_ms - bonus
}

fn is_path_diverse(a: &DialWin, b: &DialWin) -> bool {
    a.kind != b.kind
        || !same_network_endpoint(
            canonical(a.conn.remote_address()).ip(),
            canonical(b.conn.remote_address()).ip(),
        )
}

fn diversity_satisfied(winners: &[DialWin], has_alt: bool) -> bool {
    if has_alt {
        let has_sys = winners.iter().any(|w| w.kind == PathKind::System);
        let has_bypass = winners.iter().any(|w| w.kind == PathKind::PhysicalBypass);
        has_sys && has_bypass
    } else {
        let distinct_nets: HashSet<NetworkBucket> = winners
            .iter()
            .map(|w| network_bucket(canonical(w.conn.remote_address()).ip()))
            .collect();
        distinct_nets.len() >= 2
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
        && peer_addr.is_ipv4()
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
    mut arrived: mpsc::Receiver<(Connection, PathKind)>,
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

    let distinct_public_nets: HashSet<NetworkBucket> = usable_addrs
        .iter()
        .map(|a| canonical(*a).ip())
        .filter(|ip| match ip {
            IpAddr::V4(v4) => is_routable_public_ipv4(*v4),
            IpAddr::V6(_) => is_global_unicast_ipv6(*ip) && !is_tunnel_transition_ipv6(*ip),
        })
        .map(network_bucket)
        .collect();
    let has_alt = alt.is_some();
    let should_race = has_alt || distinct_public_nets.len() >= 2;

    let host_nat_info = offer.nat.as_ref();
    let host_kind = NatKind::from_wire(host_nat_info);
    let host_disco = host_nat_info.is_some_and(|n| (n.caps & DIRECT_CAP_DISCO) != 0);
    let both_birthday =
        host_disco && host_nat_info.is_some_and(|n| (n.caps & DIRECT_CAP_BIRTHDAY) != 0);
    let host_bidir = host_nat_info.is_some_and(|n| (n.caps & DIRECT_CAP_BIDIR) != 0);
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
    let mut punch_redialed: HashSet<(DialSlot, SocketAddr)> = HashSet::new();
    let mut dialed_counts = [0usize; 2];
    let mut aux_scheduled: HashSet<(DialSlot, SocketAddr)> = HashSet::new();
    let mut aux_counts = [0usize; 2];
    let mut attempts: JoinSet<Result<(PathKind, Connection)>> = JoinSet::new();
    let mut aux_fallbacks: JoinSet<(DialSlot, SocketAddr)> = JoinSet::new();

    for &addr in ordered.iter().filter(|a| is_same_lan(**a, ours)) {
        spawn_dial(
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
    let mut race_started = Instant::now();
    let mut race_deadline = race_started + CONNECT_RACE_GRACE;

    let next_punch = tokio::time::sleep(Duration::ZERO);
    tokio::pin!(next_punch);
    let mut punch_iter = 0usize;
    let mut aux_done = !(role == BirthdayRole::ProbeAsSymmetric && host_pub_v4.is_some());
    let mut arrived_open = true;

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

    let evaluate_after_winner = |winners: &[DialWin],
                                 wan_done: bool,
                                 attempts: &JoinSet<Result<(PathKind, Connection)>>,
                                 aux_fallbacks: &JoinSet<(DialSlot, SocketAddr)>,
                                 aux_done: bool,
                                 racing: &mut bool,
                                 race_started: &mut Instant,
                                 race_deadline: &mut Instant,
                                 race_grace: &mut std::pin::Pin<&mut tokio::time::Sleep>|
     -> bool {
        let has_bypass = winners.iter().any(|w| w.kind == PathKind::PhysicalBypass);
        let best_rtt_ms = winners
            .iter()
            .map(|w| w.conn.rtt().as_secs_f64() * 1000.0)
            .reduce(f64::min)
            .unwrap_or(0.0);
        let all_local_done =
            wan_done && attempts.is_empty() && aux_fallbacks.is_empty() && aux_done;

        if !should_race
            || diversity_satisfied(winners, has_alt)
            || (all_local_done && (!host_bidir || !has_alt || has_bypass))
        {
            return true;
        }

        let grace = if has_alt && !has_bypass {
            BYPASS_WAIT_GRACE
        } else if !has_alt && best_rtt_ms >= SLOW_WINNER_RTT_MS {
            SLOW_WINNER_RACE_GRACE
        } else {
            CONNECT_RACE_GRACE
        };

        let now = Instant::now();
        if !*racing {
            *racing = true;
            *race_started = now;
            *race_deadline = now + grace;
            race_grace.as_mut().reset(*race_deadline);
        } else {
            let candidate = (*race_started + grace).max(now);
            if candidate < *race_deadline {
                *race_deadline = candidate;
                race_grace.as_mut().reset(*race_deadline);
            }
        }
        false
    };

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
                        if evaluate_after_winner(
                            &winners,
                            wan_done,
                            &attempts,
                            &aux_fallbacks,
                            aux_done,
                            &mut racing,
                            &mut race_started,
                            &mut race_deadline,
                            &mut race_grace,
                        ) {
                            break;
                        }
                    } else if racing
                        && wan_done
                        && attempts.is_empty()
                        && aux_fallbacks.is_empty()
                        && (!host_bidir || !has_alt || winners.iter().any(|w| w.kind == PathKind::PhysicalBypass))
                    {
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
                            false,
                            &mut attempts,
                            &mut dialed,
                            &mut punch_redialed,
                            &mut dialed_counts,
                        );
                        if let Some(alt_tr) = alt {
                            spawn_dial(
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
                    if racing
                        && attempts.is_empty()
                        && aux_fallbacks.is_empty()
                        && aux_done
                        && (!host_bidir || !has_alt || winners.iter().any(|w| w.kind == PathKind::PhysicalBypass))
                    {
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
                                true,
                                &mut attempts,
                                &mut dialed,
                                &mut punch_redialed,
                                &mut dialed_counts,
                            );
                        }
                        PunchKind::Pong | PunchKind::Ready => {
                            spawn_dial(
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
                                    true,
                                    &mut attempts,
                                    &mut dialed,
                                    &mut punch_redialed,
                                    &mut dialed_counts,
                                );
                            }
                            PunchKind::Pong | PunchKind::Ready => {
                                spawn_dial(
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
                    winners.push(DialWin {
                        kind,
                        conn,
                        method,
                        aux_ep: None,
                    });
                    if evaluate_after_winner(
                        &winners,
                        wan_done,
                        &attempts,
                        &aux_fallbacks,
                        aux_done,
                        &mut racing,
                        &mut race_started,
                        &mut race_deadline,
                        &mut race_grace,
                    ) {
                        break;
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
                        if evaluate_after_winner(
                            &winners,
                            wan_done,
                            &attempts,
                            &aux_fallbacks,
                            aux_done,
                            &mut racing,
                            &mut race_started,
                            &mut race_deadline,
                            &mut race_grace,
                        ) {
                            break;
                        }
                    } else if racing
                        && wan_done
                        && attempts.is_empty()
                        && aux_fallbacks.is_empty()
                        && aux_done
                        && (!host_bidir || !has_alt || winners.iter().any(|w| w.kind == PathKind::PhysicalBypass))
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
    while let Ok((extra, _)) = arrived.try_recv() {
        extra.close(0u32.into(), b"lost");
    }

    if winners.is_empty() {
        let _ = timed_out;
        return Err(anyhow::anyhow!("timed out connecting the direct path"));
    }

    winners.sort_by(|a, b| {
        score_winner(a, ours)
            .total_cmp(&score_winner(b, ours))
            .then_with(|| {
                (b.kind == PathKind::PhysicalBypass).cmp(&(a.kind == PathKind::PhysicalBypass))
            })
    });

    let mut iter = winners.into_iter();
    let primary = iter.next().unwrap();
    let mut secondary: Option<DialWin> = None;
    for w in iter {
        if secondary.is_none() && is_path_diverse(&primary, &w) {
            secondary = Some(w);
        } else {
            close_dial_win(w, b"lost");
        }
    }

    Ok((primary, secondary))
}

#[allow(clippy::too_many_arguments)]
fn spawn_dial(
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

    match endpoint.connect_with(config.clone(), addr, SERVER_NAME) {
        Ok(connecting) => {
            attempts.spawn(async move {
                match connecting.await {
                    Ok(conn) => Ok((kind, conn)),
                    Err(e) => {
                        debug!(%addr, kind = kind.label(), "direct QUIC dial failed: {e:#}");
                        Err(e.into())
                    }
                }
            });
        }
        Err(e) => {
            debug!(%addr, kind = kind.label(), "skipping unusable direct candidate: {e:#}");
        }
    }
}
