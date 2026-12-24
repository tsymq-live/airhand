use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use airhand_proto::SessionLane;
use airhand_proto::session::{DirectOffer, HostDatagram, HostMsg};
use anyhow::{Context, Result};
use quinn::{Connection, Endpoint, RecvStream};
use tokio::sync::{Notify, Semaphore, mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use super::birthday::{host_probe, spray_ports};
use super::nat::{NatKind, NatProfile, probe_nat};
use super::portmap::PortMapper;
use super::punch::{PunchKind, PunchPacket, derive_token, sequential_ports};
use super::select::{PROBE_EVERY, Selector, Switch};
use super::tls::{self, Cert, SERVER_NAME};
use super::{
    DirectPathHint, DirectPathStore, MemoryDirectPathStore, Punch, Via, candidates, canonical,
    distinct_public_v4_targets, is_global_unicast_ipv6, is_hint_priority_addr, is_local_or_private,
    is_same_lan, is_tunnel_transition_ipv6, merge_candidates, order_peer_candidates_with_hint,
    usable,
};
use crate::bypass;
use crate::clock::now_us;
use crate::debug::{HostDirectState, canonical_addr};
use crate::host::{Acks, Outbox, Request};
use crate::lanes::{Feed, accept_direct_via, open_lane};
use crate::net::DirectTransport;
use crate::paths::{DatagramSender, PathKind, Paths};
use crate::tasks::OwnedTask;

const MAX_ARRIVING: usize = 64;
const EXPECT_QUEUE: usize = 32;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_millis(6500);
const CHOOSE_OPEN_MARGIN: Duration = Duration::from_secs(4);
const DIAL_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(4);
const ROUND_FINALIZE_WINDOW: Duration = Duration::from_millis(7500);
const MIN_DUAL_ATTACH_TAIL: Duration = Duration::from_millis(2500);
const HOST_REV_DIAL_GRACE: Duration = Duration::from_millis(150);
const MAX_REV_DIALS_PER_SLOT: usize = 64;
const FAST_PUNCH_EVERY: Duration = Duration::from_millis(80);
const FAST_PUNCHES: usize = 8;
const SLOW_PUNCH_EVERY: Duration = Duration::from_millis(250);
const MAX_SEQ_TARGETS: usize = 16;
// Delay after a completed round. Keep the long-run degraded retry cap,
// but avoid spending tens of seconds idle during the first recovery attempts.
fn upgrade_delay(step: usize, degraded: bool) -> Duration {
    let normal = UPGRADE_BACKOFF[step];
    if degraded {
        normal.min(Duration::from_secs([1, 2, 5, 12][step]))
    } else {
        normal
    }
}

fn manual_request(a: &DirectOffer) -> bool {
    a.round == 0 && a.addrs.is_empty() && a.cert == [0; 32]
}

const RETRY_AFTER_LOSS: Duration = Duration::from_secs(2);
const RETRY_AFTER_FAILURE: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(3)];
const TOPOLOGY_CHECK_EVERY: Duration = Duration::from_secs(20);
const TOPOLOGY_RETRY_AFTER: Duration = Duration::from_secs(120);
use super::recovery::HIGH_COST_MS as UPGRADE_HIGH_RTT_MS;
#[cfg(not(test))]
const UPGRADE_BACKOFF: [Duration; 4] = [
    Duration::from_secs(6),
    Duration::from_secs(10),
    Duration::from_secs(30),
    Duration::from_secs(90),
];
#[cfg(test)]
const UPGRADE_BACKOFF: [Duration; 4] = [
    Duration::from_secs(3),
    Duration::from_secs(6),
    Duration::from_secs(12),
    Duration::from_secs(24),
];

#[derive(Default)]
struct HubState {
    offering: usize,
    expecting: HashMap<[u8; 32], mpsc::Sender<(Connection, PathKind)>>,
}

pub struct DirectHub {
    endpoint: Endpoint,
    punch: Punch,
    primary_kind: PathKind,
    alt: Option<DirectTransport>,
    relay: Connection,
    cert: Arc<Cert>,
    state: Arc<Mutex<HubState>>,
    expected: Arc<Notify>,
    reflectors: Mutex<Vec<SocketAddr>>,
    bypass_reflectors: Mutex<Vec<SocketAddr>>,
    portmap: Arc<PortMapper>,
    direct_hints: Mutex<Arc<dyn DirectPathStore>>,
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

struct Expecting(Arc<DirectHub>, [u8; 32], mpsc::Sender<(Connection, PathKind)>);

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
        Self::start_with_alt(endpoint, punch, relay, PathKind::System, None, Vec::new())
    }

    pub fn start_with_alt(
        endpoint: &Endpoint,
        punch: &Punch,
        relay: &Connection,
        primary_kind: PathKind,
        alt: Option<DirectTransport>,
        bypass_server_addrs: Vec<SocketAddr>,
    ) -> Result<(Arc<Self>, OwnedTask<()>)> {
        let cert = Cert::generate()?;
        let srv_cfg = tls::server_config(&cert)?;
        endpoint.set_server_config(Some(srv_cfg.clone()));
        if let Some(ref a) = alt {
            a.endpoint.set_server_config(Some(srv_cfg));
        }

        let portmap = match (&alt, primary_kind) {
            (Some(a), _) if a.kind == PathKind::PhysicalBypass => {
                Self::init_portmap(&a.endpoint, &a.punch)
            }
            _ => Self::init_portmap(endpoint, punch),
        };

        let relay_peer = canonical(relay.remote_address());
        let initial_reflectors = vec![relay_peer];
        let mut initial_bypass_reflectors = Vec::new();
        for addr in bypass_server_addrs {
            let c = canonical(addr);
            if c.port() != 0
                && !bypass::is_fake_or_tun_ip(c.ip())
                && !initial_bypass_reflectors.contains(&c)
            {
                initial_bypass_reflectors.push(c);
            }
        }
        if initial_bypass_reflectors.is_empty() && !bypass::is_fake_or_tun_ip(relay_peer.ip()) {
            initial_bypass_reflectors.push(relay_peer);
        }

        let hub = Arc::new(Self {
            endpoint: endpoint.clone(),
            punch: punch.clone(),
            primary_kind,
            alt: alt.clone(),
            relay: relay.clone(),
            cert: Arc::new(cert),
            state: Arc::default(),
            expected: Arc::default(),
            reflectors: Mutex::new(initial_reflectors),
            bypass_reflectors: Mutex::new(initial_bypass_reflectors),
            portmap,
            direct_hints: Mutex::new(Arc::new(MemoryDirectPathStore::default())),
        });
        let hub_primary = hub.clone();
        let hub_alt = hub.clone();
        let task = OwnedTask(tokio::spawn(async move {
            let primary_ep = hub_primary.endpoint.clone();
            let primary_kind = hub_primary.primary_kind;
            let primary_fut = hub_primary.accept_on(primary_ep, primary_kind);
            if let Some(ref a) = alt {
                let alt_fut = hub_alt.accept_on(a.endpoint.clone(), a.kind);
                tokio::join!(primary_fut, alt_fut);
            } else {
                primary_fut.await;
            }
        }));
        Ok((hub, task))
    }

    // Keep the signaling endpoint and its accept loop intact. Share the
    // authenticated rendezvous with a listener owned only by this round.
    async fn recovery_round(self: &Arc<Self>, round: u32, degraded: bool) -> (Arc<Self>, Option<OwnedTask<()>>) {
        if !super::recovery::refresh_due(round, degraded) {
            return (self.clone(), None);
        }
        let Some(fresh) = super::recovery::refresh(
            &self.punch, self.alt_endpoint(), &self.cert, round, "host",
        ).await else {
            return (self.clone(), None);
        };
        let listener = OwnedTask(tokio::spawn(self.clone().accept_on(fresh.endpoint.clone(), fresh.kind)));
        let hub = Self {
            endpoint: self.endpoint.clone(),
            punch: self.punch.clone(),
            primary_kind: self.primary_kind,
            alt: Some(fresh),
            relay: self.relay.clone(),
            cert: self.cert.clone(),
            state: self.state.clone(),
            expected: self.expected.clone(),
            reflectors: Mutex::new(self.reflectors_for(PathKind::System)),
            bypass_reflectors: Mutex::new(self.reflectors_for(PathKind::PhysicalBypass)),
            portmap: PortMapper::disabled(),
            direct_hints: Mutex::new(self.direct_hints()),
        };
        (Arc::new(hub), Some(listener))
    }

    pub fn set_direct_hints(&self, store: Arc<dyn DirectPathStore>) {
        *self.direct_hints.lock().unwrap() = store;
    }

    pub fn direct_hints(&self) -> Arc<dyn DirectPathStore> {
        self.direct_hints.lock().unwrap().clone()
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
            Ok(local) if local.port() != 0 => {
                PortMapper::start_with_uplink(local.port(), punch.uplink().cloned())
            }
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

    pub(crate) fn update_bypass_reflectors(&self, addrs: Vec<SocketAddr>) {
        let mut guard = self.bypass_reflectors.lock().unwrap();
        let mut next = Vec::new();
        let relay_peer = canonical(self.relay.remote_address());
        if !bypass::is_fake_or_tun_ip(relay_peer.ip()) {
            next.push(relay_peer);
        }
        for raw in addrs {
            let addr = canonical(raw);
            if addr.port() != 0
                && !bypass::is_fake_or_tun_ip(addr.ip())
                && !next.contains(&addr)
            {
                next.push(addr);
            }
        }
        *guard = next;
    }

    fn reflectors_for(&self, kind: PathKind) -> Vec<SocketAddr> {
        match kind {
            PathKind::System => self.reflectors.lock().unwrap().clone(),
            PathKind::PhysicalBypass => {
                let by = self.bypass_reflectors.lock().unwrap().clone();
                if !by.is_empty() {
                    return by;
                }
                self.reflectors
                    .lock()
                    .unwrap()
                    .iter()
                    .copied()
                    .filter(|a| !bypass::is_fake_or_tun_ip(a.ip()))
                    .collect()
            }
        }
    }

    pub(crate) fn alt_endpoint(&self) -> Option<&DirectTransport> {
        self.alt.as_ref()
    }

    fn offering(self: &Arc<Self>) -> Offering {
        self.state.lock().unwrap().offering += 1;
        Offering(self.clone())
    }

    fn expect(
        self: &Arc<Self>,
        controller: [u8; 32],
    ) -> (mpsc::Receiver<(Connection, PathKind)>, Expecting) {
        let (tx, rx) = mpsc::channel(EXPECT_QUEUE);
        self.state.lock().unwrap().expecting.insert(controller, tx.clone());
        self.expected.notify_waiters();
        (rx, Expecting(self.clone(), controller, tx))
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
                    Ok(Err(e)) => debug!(%from, "refused a direct connection: {e:#}"),
                    Err(_) => debug!(%from, "a direct connection isn't expected by any session"),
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
    pub prefer_direct: bool,
    pub link: HostLink,
    pub peer_key: [u8; 32],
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
    Both,
}

fn select_host_birthday_role(
    host_kind: NatKind,
    ctrl_kind: NatKind,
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
        return BirthdayRole::SprayAsCone;
    }
    if (host_kind.is_symmetric() && ctrl_kind.is_cone_like())
        || (host_kind.is_symmetric() && ctrl_kind == NatKind::Unknown)
        || (host_kind == NatKind::Unknown && ctrl_kind.is_cone_like())
    {
        return BirthdayRole::ProbeAsSymmetric;
    }
    BirthdayRole::Both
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

async fn gather_host_nat_and_candidates(
    hub: &DirectHub,
    observed: SocketAddr,
    round: u32,
) -> (NatProfile, Option<NatProfile>, Vec<SocketAddr>) {
    let port_mapped = hub.portmap.external_global();
    let primary_pm = (hub.alt.is_none() || hub.primary_kind == PathKind::PhysicalBypass)
        .then_some(port_mapped)
        .flatten();
    let alt_pm = hub
        .alt
        .as_ref()
        .filter(|a| a.kind == PathKind::PhysicalBypass)
        .and(port_mapped);

    let refl_primary = hub.reflectors_for(hub.primary_kind);
    let primary_fut = async {
        let nat = probe_nat(&hub.punch, observed, &refl_primary, primary_pm, round).await;
        let cands = candidates(&hub.endpoint, &hub.relay, &nat, round, hub.punch.uplink()).await;
        (nat, cands)
    };

    if let Some(alt) = hub.alt_endpoint() {
        let refl_alt = hub.reflectors_for(alt.kind);
        let alt_fut = async {
            let nat = super::nat::probe_socket(&alt.punch, observed, &refl_alt, alt_pm, false, round).await;
            let cands =
                candidates(&alt.endpoint, &hub.relay, &nat, round, alt.punch.uplink()).await;
            (nat, cands)
        };
        let ((p_nat, p_cands), (a_nat, a_cands)) = tokio::join!(primary_fut, alt_fut);
        let merged = if alt.kind == PathKind::PhysicalBypass
            && hub.primary_kind != PathKind::PhysicalBypass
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
        let (hub, _listener) = s.link.hub.recovery_round(round, failures > 0).await;
        let (primary_nat, alt_nat, ours) =
            gather_host_nat_and_candidates(&hub, s.link.observed, round).await;
        let alt_kind = hub.alt_endpoint().map(|a| a.kind);
        let effective_nat = select_effective_nat(
            hub.primary_kind,
            &primary_nat,
            alt_kind,
            alt_nat.as_ref(),
        );
        let last_nat_signature = Some((
            primary_nat.kind,
            primary_nat.observed_v4,
            primary_nat.observed_v6,
        ));
        let display_observed = select_display_observed(
            hub.primary_kind,
            &primary_nat,
            alt_kind,
            alt_nat.as_ref(),
        );
        {
            let mut d = s.debug.lock().unwrap();
            d.state = "probing".into();
            d.round = round;
            d.failures = failures as u32;
            d.observed_addr = Some(canonical_addr(display_observed));
            d.nat_type = Some(effective_nat.kind.label().to_string());
            d.port_mapped_addr = primary_nat
                .port_mapped
                .or_else(|| alt_nat.as_ref().and_then(|a| a.port_mapped))
                .map(canonical_addr);
            d.direct_method = None;
            d.prflx_discovered = 0;
            d.local_candidates = ours.iter().copied().map(canonical_addr).collect();
            d.direct_peer_addr = None;
            d.active_direct_kind = None;
            d.alt_direct_peer_addr = None;
            d.alt_direct_kind = None;
            d.selector_alt_direct_rtt_ms = None;
            d.selector_relay_score_ms = None;
            d.selector_direct_score_ms = None;
            d.selector_alt_direct_score_ms = None;
            d.media_path = "relay".into();
        }
        debug!(
            session_id = s.session_id,
            round,
            nat = ?effective_nat.kind,
            ?ours,
            "offering a direct path"
        );
        let offering = hub.offering();
        let offer = DirectOffer {
            round,
            addrs: ours.clone(),
            cert: hub.cert.fingerprint,
            nat: effective_nat.to_wire(),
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
        let established = establish(
            &hub,
            &s.peer_key,
            s.session_id,
            &mut s.answers,
            &s.debug,
            round,
            effective_nat,
            &ours,
            offering,
        )
        .await;
        let used = match established {
            Some(est) => {
                let peer_str = canonical_addr(est.conn.remote_address());
                info!(
                    session_id = s.session_id,
                    peer = %est.conn.remote_address(),
                    kind = est.kind.label(),
                    method = est.method,
                    "direct path established"
                );
                {
                    let mut d = s.debug.lock().unwrap();
                    d.state = "established".into();
                    d.direct_peer_addr = Some(peer_str);
                    d.active_direct_kind = Some(est.kind.label().to_string());
                    d.direct_method = Some(est.method.to_string());
                }
                serve(&mut s, &mut round, est).await
            }
            None => false,
        };
        if used {
            failures = 0;
            {
                let mut d = s.debug.lock().unwrap();
                d.failures = 0;
                d.direct_peer_addr = None;
                d.active_direct_kind = None;
                d.alt_direct_peer_addr = None;
                d.alt_direct_kind = None;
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
            d.active_direct_kind = None;
            d.alt_direct_peer_addr = None;
            d.alt_direct_kind = None;
            d.media_path = "relay".into();
        }

        let baseline_ips = snapshot_candidate_ips(&hub, &primary_nat, round).await;
        let monitor_start = Instant::now();
        loop {
            tokio::select! {
                ans = s.answers.recv() => {
                    let Some(ans) = ans else { return; };
                    if manual_request(&ans) {
                        failures = 0;
                        break;
                    }
                }
                () = tokio::time::sleep(TOPOLOGY_CHECK_EVERY) => {}
            }
            if s.answers.is_closed() {
                return;
            }
            let current_pm = hub.portmap.external_global();
            let refl_primary = hub.reflectors_for(hub.primary_kind);
            let current_nat =
                probe_nat(&hub.punch, s.link.observed, &refl_primary, current_pm, round).await;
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

async fn snapshot_candidate_ips(
    hub: &DirectHub,
    nat: &NatProfile,
    round: u32,
) -> HashSet<SocketAddr> {
    let mut set: HashSet<SocketAddr> =
        candidates(&hub.endpoint, &hub.relay, nat, round, hub.punch.uplink())
            .await
            .into_iter()
            .collect();
    if let Some(alt) = hub.alt_endpoint() {
        set.extend(candidates(&alt.endpoint, &hub.relay, nat, round, alt.punch.uplink()).await);
    }
    set
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RevSlot {
    Primary,
    Alt,
}

struct HostCandidate {
    conn: Connection,
    kind: PathKind,
    is_reverse: bool,
    is_birthday: bool,
    aux_ep: Option<Endpoint>,
}

struct LeftoverDirect {
    conn: Connection,
    kind: PathKind,
    is_reverse: bool,
    is_birthday: bool,
    pre: Option<RecvStream>,
    aux_ep: Option<Endpoint>,
}

#[derive(Clone)]
struct HostMethodCtx {
    role: BirthdayRole,
    ordered: Vec<SocketAddr>,
    seq_predicted: HashSet<SocketAddr>,
    prflx_targets: Arc<Mutex<HashSet<SocketAddr>>>,
    host_port_mapped: bool,
    ours: Vec<SocketAddr>,
}

fn classify_host_method(
    ctx: &HostMethodCtx,
    peer_addr: SocketAddr,
    is_reverse: bool,
    is_birthday: bool,
) -> &'static str {
    let is_prflx = ctx.prflx_targets.lock().unwrap().contains(&peer_addr);
    if is_birthday {
        "birthday_host"
    } else if is_reverse {
        if is_prflx {
            "reverse_prflx"
        } else if is_same_lan(peer_addr, &ctx.ours) {
            "reverse_lan"
        } else if is_global_unicast_ipv6(peer_addr.ip())
            && !is_tunnel_transition_ipv6(peer_addr.ip())
        {
            "reverse_ipv6"
        } else {
            "reverse_direct"
        }
    } else if matches!(ctx.role, BirthdayRole::SprayAsCone | BirthdayRole::Both)
        && peer_addr.is_ipv4()
        && !ctx.ordered.contains(&peer_addr)
    {
        "birthday_ctrl"
    } else if is_prflx {
        "prflx_direct"
    } else if ctx.seq_predicted.contains(&peer_addr) {
        "sequential_port"
    } else if ctx.host_port_mapped
        && peer_addr.is_ipv4()
        && !is_local_or_private(peer_addr.ip())
    {
        "port_mapped"
    } else if is_global_unicast_ipv6(peer_addr.ip())
        && !is_tunnel_transition_ipv6(peer_addr.ip())
    {
        "ipv6_direct"
    } else if is_same_lan(peer_addr, &ctx.ours) {
        "lan_direct"
    } else {
        "quic_direct"
    }
}

struct EstablishedDirect {
    conn: Connection,
    kind: PathKind,
    first: RecvStream,
    method: &'static str,
    round_start: Instant,
    method_ctx: Option<HostMethodCtx>,
    _aux_ep: Option<Endpoint>,
    leftovers: Vec<LeftoverDirect>,
    arrived: Option<mpsc::Receiver<HostCandidate>>,
    _offering: Option<Offering>,
    _expecting: Option<Expecting>,
    _arrived_fwd: Option<OwnedTask<()>>,
    _rev_task: Option<OwnedTask<()>>,
    _explore_task: Option<OwnedTask<()>>,
}

struct ActiveSlot {
    conn: Connection,
    kind: PathKind,
    method: &'static str,
    tasks: Vec<OwnedTask<()>>,
    _aux_ep: Option<Endpoint>,
}

fn already_attached(
    primary: &Option<ActiveSlot>,
    alt: &Option<ActiveSlot>,
    kind: PathKind,
    peer: SocketAddr,
) -> bool {
    [primary, alt].into_iter().flatten().any(|slot| {
        slot.conn.close_reason().is_none()
            && super::recovery::duplicate(slot.kind, slot.conn.remote_address(), kind, peer)
    })
}

fn spawn_rev_dial(
    report: &Arc<super::recovery::DialReport>,
    hub: &DirectHub,
    slot: RevSlot,
    config: &quinn::ClientConfig,
    addr: SocketAddr,
    is_punch: bool,
    attempts: &mut JoinSet<Result<(PathKind, Connection)>>,
    dialed: &mut HashSet<(RevSlot, SocketAddr)>,
    punch_redialed: &mut HashSet<(RevSlot, SocketAddr)>,
    dialed_counts: &mut [usize; 2],
) {
    let (ep, kind) = match slot {
        RevSlot::Primary => (&hub.endpoint, hub.primary_kind),
        RevSlot::Alt => match hub.alt_endpoint() {
            Some(a) => (&a.endpoint, a.kind),
            None => return,
        },
    };
    let addr = canonical(addr);
    if kind == PathKind::PhysicalBypass && bypass::is_fake_or_tun_ip(addr.ip()) {
        return;
    }
    let Ok(local) = ep.local_addr() else {
        return;
    };
    if addr.port() == 0 || (addr.is_ipv6() && local.is_ipv4()) {
        return;
    }
    let slot_idx = match slot {
        RevSlot::Primary => 0,
        RevSlot::Alt => 1,
    };
    if dialed.contains(&(slot, addr)) {
        if !is_punch
            || punch_redialed.len() >= MAX_REV_DIALS_PER_SLOT * 2
            || !punch_redialed.insert((slot, addr))
        {
            return;
        }
    } else {
        if dialed_counts[slot_idx] >= MAX_REV_DIALS_PER_SLOT {
            return;
        }
        dialed.insert((slot, addr));
        dialed_counts[slot_idx] += 1;
    }

    let attempt = report.attempt(kind, addr);
    match ep.connect_with(config.clone(), addr, SERVER_NAME) {
        Ok(connecting) => {
            attempts.spawn(async move {
                match tokio::time::timeout(DIAL_ATTEMPT_TIMEOUT, connecting).await {
                    Ok(Ok(conn)) => {
                        if let Some(a) = attempt { a.finish(Ok(())); }
                        if kind == PathKind::PhysicalBypass {
                            tracing::info!(%addr, local = ?conn.local_ip(), rtt_ms = conn.rtt().as_secs_f64() * 1000.0,
                                "host physical QUIC handshake completed");
                        }
                        Ok((kind, conn))
                    }
                    Ok(Err(e)) => {
                        if let Some(a) = attempt { a.finish(Err(Some(e.to_string()))); }
                        debug!(%addr, kind = kind.label(), "host reverse QUIC dial failed: {e:#}");
                        Err(e.into())
                    }
                    Err(_) => {
                        if let Some(a) = attempt { a.finish(Err(None)); }
                        debug!(%addr, kind = kind.label(), "host reverse QUIC dial timed out");
                        Err(anyhow::anyhow!("reverse dial attempt timed out"))
                    }
                }
            });
        }
        Err(e) => {
            if let Some(a) = attempt { a.finish(Err(Some(e.to_string()))); }
            debug!(%addr, kind = kind.label(), "skipping unusable reverse dial candidate: {e:#}");
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn establish(
    hub: &Arc<DirectHub>,
    peer_key: &[u8; 32],
    session_id: u64,
    answers: &mut mpsc::Receiver<DirectOffer>,
    debug: &Arc<Mutex<HostDirectState>>,
    round: u32,
    host_nat: &NatProfile,
    ours: &[SocketAddr],
    offering: Offering,
) -> Option<EstablishedDirect> {
    const MAX_PRFLX_TARGETS: usize = 32;
    let answer = tokio::time::timeout(ANSWER_TIMEOUT, async {
        loop {
            let a = answers.recv().await?;
            if a.round == round {
                return Some(a);
            }
        }
    })
    .await
    .ok()
    .flatten()?;

    let round_start = Instant::now();
    let hint = hub.direct_hints().load(peer_key);

    let mut usable_addrs = usable(&answer.addrs, &hub.endpoint);
    if let Some(alt) = hub.alt_endpoint() {
        for addr in usable(&answer.addrs, &alt.endpoint) {
            if !usable_addrs.contains(&addr) {
                usable_addrs.push(addr);
            }
        }
    }
    let ordered = order_peer_candidates_with_hint(&usable_addrs, ours, hint.as_ref());
    {
        let mut d = debug.lock().unwrap();
        d.peer_candidates = answer.addrs.iter().copied().map(canonical_addr).collect();
    }

    let ctrl_kind = NatKind::from_wire(answer.nat);
    let role = select_host_birthday_role(
        host_nat.kind,
        ctrl_kind,
        round,
        hint.as_ref().is_some_and(DirectPathHint::used_birthday)
            || super::recovery::early_birthday(
                hub.primary_kind,
                hub.alt_endpoint().map(|a| a.kind),
                host_nat.kind,
                ctrl_kind,
            ),
    );

    let (mut inbound_arrived, expecting) = hub.expect(answer.cert);
    let (cand_tx, mut cand_rx) = mpsc::channel::<HostCandidate>(64);
    let arrived_fwd = OwnedTask(tokio::spawn({
        let cand_tx = cand_tx.clone();
        async move {
            while let Some((conn, kind)) = inbound_arrived.recv().await {
                if cand_tx
                    .send(HostCandidate {
                        conn,
                        kind,
                        is_reverse: false,
                        is_birthday: false,
                        aux_ep: None,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
            while let Ok((conn, _)) = inbound_arrived.try_recv() {
                conn.close(0u32.into(), b"lost");
            }
        }
    }));

    let token = derive_token(&hub.cert.fingerprint, &answer.cert, round);
    let (mut punch_rx, _punch_guard) = hub.punch.register(token);
    let (mut alt_punch_rx, _alt_punch_guard) = match hub.alt_endpoint() {
        Some(alt) => {
            let (rx, guard) = alt.punch.register(token);
            (Some(rx), Some(guard))
        }
        None => (None, None),
    };

    let mut punch_targets = ordered.clone();
    let mut seq_predicted: HashSet<SocketAddr> = HashSet::new();
    let ctrl_pub_v4s = distinct_public_v4_targets(&ordered, 3);
    if let NatKind::SymmetricSeq(delta) = ctrl_kind {
        let seq_bases: Vec<SocketAddr> = if !ctrl_pub_v4s.is_empty() {
            ctrl_pub_v4s.iter().copied().take(2).collect()
        } else {
            ordered.iter().copied().find(|a| a.is_ipv4()).into_iter().collect()
        };
        for ctrl_pub in seq_bases {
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
    }

    let mut known_targets: HashSet<SocketAddr> = punch_targets.iter().copied().collect();
    let prflx_targets: Arc<Mutex<HashSet<SocketAddr>>> = Arc::new(Mutex::new(HashSet::new()));

    debug!(
        session_id,
        round,
        ?ordered,
        ?ctrl_kind,
        ?role,
        seq_count = seq_predicted.len(),
        has_hint = hint.is_some(),
        "punching"
    );

    let (rev_req_tx, rev_task) = match tls::client_config(&hub.cert, answer.cert) {
        Ok(client_cfg) => {
            let (req_tx, mut req_rx) = mpsc::channel::<(RevSlot, SocketAddr, bool)>(256);
            let hub_rev = hub.clone();
            let cand_tx_rev = cand_tx.clone();
            let task = OwnedTask(tokio::spawn(async move {
                let mut dialed = HashSet::new();
                let mut punch_redialed = HashSet::new();
                let mut dialed_counts = [0usize; 2];
                let report = super::recovery::DialReport::new(round, "host");
                let mut rev_attempts: JoinSet<Result<(PathKind, Connection)>> = JoinSet::new();
                let mut req_open = true;
                loop {
                    if !req_open && rev_attempts.is_empty() {
                        break;
                    }
                    tokio::select! {
                        req = req_rx.recv(), if req_open => {
                            match req {
                                Some((slot, addr, is_punch)) => {
                                    spawn_rev_dial(
                                        &report,
                                        &hub_rev,
                                        slot,
                                        &client_cfg,
                                        addr,
                                        is_punch,
                                        &mut rev_attempts,
                                        &mut dialed,
                                        &mut punch_redialed,
                                        &mut dialed_counts,
                                    );
                                }
                                None => {
                                    req_open = false;
                                }
                            }
                        }
                        done = rev_attempts.join_next(), if !rev_attempts.is_empty() => {
                            if let Some(Ok(Ok((kind, conn)))) = done {
                                if let Err(mpsc::error::SendError(cand)) = cand_tx_rev
                                    .send(HostCandidate {
                                        conn,
                                        kind,
                                        is_reverse: true,
                                        is_birthday: false,
                                        aux_ep: None,
                                    })
                                    .await
                                {
                                    cand.conn.close(0u32.into(), b"lost");
                                    break;
                                }
                            }
                        }
                    }
                }
                while let Some(res) = rev_attempts.try_join_next() {
                    if let Ok(Ok((_, c))) = res {
                        c.close(0u32.into(), b"lost");
                    }
                }
            }));
            (Some(req_tx), Some(task))
        }
        Err(e) => {
            debug!(session_id, "host reverse QUIC config failed: {e:#}");
            (None, None)
        }
    };
    let cand_tx_bday = cand_tx.clone();
    drop(cand_tx);

    if let Some(ref tx) = rev_req_tx {
        for &addr in ordered
            .iter()
            .filter(|a| is_same_lan(**a, ours) || is_hint_priority_addr(**a, ours, hint.as_ref()))
        {
            let prefer_alt_first = hint.as_ref().is_some_and(|h| h.kind != hub.primary_kind)
                && is_hint_priority_addr(addr, ours, hint.as_ref());
            if prefer_alt_first && hub.alt_endpoint().is_some() {
                let _ = tx.try_send((RevSlot::Alt, addr, false));
            }
            let _ = tx.try_send((RevSlot::Primary, addr, false));
            if !prefer_alt_first && hub.alt_endpoint().is_some() {
                let _ = tx.try_send((RevSlot::Alt, addr, false));
            }
            if is_hint_priority_addr(addr, ours, hint.as_ref()) {
                let pkt = PunchPacket::ping(token, rand::random());
                if !(hub.primary_kind == PathKind::PhysicalBypass
                    && bypass::is_fake_or_tun_ip(addr.ip()))
                {
                    hub.punch.send_punch(addr, &pkt);
                }
                if let Some(alt) = hub.alt_endpoint()
                    && !(alt.kind == PathKind::PhysicalBypass
                        && bypass::is_fake_or_tun_ip(addr.ip()))
                {
                    alt.punch.send_punch(addr, &pkt);
                }
            }
        }
    }

    let ctrl_pub_v4s = ctrl_pub_v4s;
    let should_spray =
        matches!(role, BirthdayRole::SprayAsCone | BirthdayRole::Both) && !ctrl_pub_v4s.is_empty();
    let should_probe = matches!(role, BirthdayRole::ProbeAsSymmetric | BirthdayRole::Both)
        && !ctrl_pub_v4s.is_empty();

    let spray_targets: Vec<(std::net::IpAddr, HashSet<u16>, Vec<u16>)> = if should_spray {
        ctrl_pub_v4s
            .iter()
            .map(|ctrl_pub| {
                let avoid: HashSet<u16> = ordered
                    .iter()
                    .filter(|a| a.ip() == ctrl_pub.ip())
                    .map(|a| a.port())
                    .collect();
                let mut peer_hint_ports = vec![ctrl_pub.port()];
                for a in ordered.iter().filter(|a| a.ip() == ctrl_pub.ip()) {
                    if !peer_hint_ports.contains(&a.port()) {
                        peer_hint_ports.push(a.port());
                    }
                }
                (ctrl_pub.ip(), avoid, peer_hint_ports)
            })
            .collect()
    } else {
        Vec::new()
    };

    let method_ctx = HostMethodCtx {
        role,
        ordered,
        seq_predicted,
        prflx_targets: prflx_targets.clone(),
        host_port_mapped: host_nat.port_mapped.is_some(),
        ours: ours.to_vec(),
    };

    let hub_explore = hub.clone();
    let debug_explore = debug.clone();
    let answer_cert = answer.cert;
    let explore_task = OwnedTask(tokio::spawn(async move {
        let _guards = (_punch_guard, _alt_punch_guard);
        let (birthday_punch, birthday_kind) = hub_explore
            .alt_endpoint()
            .filter(|a| a.kind == PathKind::PhysicalBypass)
            .map(|a| (a.punch.clone(), a.kind))
            .unwrap_or_else(|| (hub_explore.punch.clone(), hub_explore.primary_kind));

        let spray_task = async {
            if should_spray {
                spray_ports(&birthday_punch, &spray_targets, token).await;
            }
        };

        let aux_probe_task = async {
            let cand_tx_bday = cand_tx_bday;
            if should_probe {
                let (bday_tx, mut bday_rx) = mpsc::channel::<(Connection, Endpoint)>(16);
                let fwd = async {
                    while let Some((conn, aux_ep)) = bday_rx.recv().await {
                        if let Err(mpsc::error::SendError(mut cand)) = cand_tx_bday
                            .send(HostCandidate {
                                conn,
                                kind: birthday_kind,
                                is_reverse: false,
                                is_birthday: true,
                                aux_ep: Some(aux_ep),
                            })
                            .await
                        {
                            cand.conn.close(0u32.into(), b"lost");
                            drop(cand.aux_ep.take());
                            break;
                        }
                    }
                };
                let probe = host_probe(
                    &birthday_punch,
                    &ctrl_pub_v4s,
                    token,
                    &hub_explore.cert,
                    answer_cert,
                    CONNECT_TIMEOUT,
                    bday_tx,
                );
                tokio::join!(probe, fwd);
            }
        };

        let send_punch_to = |punch: &Punch, kind: PathKind, addr: SocketAddr, pkt: &PunchPacket| {
            if kind == PathKind::PhysicalBypass && bypass::is_fake_or_tun_ip(addr.ip()) {
                return;
            }
            punch.send_punch(addr, pkt);
        };

        let punch_driver = async {
            let mut iter = 0usize;
            let next_tick = tokio::time::sleep(Duration::ZERO);
            let rev_wan_grace = tokio::time::sleep(HOST_REV_DIAL_GRACE);
            tokio::pin!(next_tick);
            tokio::pin!(rev_wan_grace);
            let mut rev_wan_done = rev_req_tx.is_none();
            loop {
                tokio::select! {
                    () = &mut next_tick => {
                        for &addr in &punch_targets {
                            let pkt = PunchPacket::ping(token, rand::random());
                            send_punch_to(&hub_explore.punch, hub_explore.primary_kind, addr, &pkt);
                            if let Some(alt) = hub_explore.alt_endpoint() {
                                send_punch_to(&alt.punch, alt.kind, addr, &pkt);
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
                    () = &mut rev_wan_grace, if !rev_wan_done => {
                        rev_wan_done = true;
                        if let Some(ref tx) = rev_req_tx {
                            for &addr in &punch_targets {
                                let _ = tx.try_send((RevSlot::Primary, addr, false));
                                if hub_explore.alt_endpoint().is_some() {
                                    let _ = tx.try_send((RevSlot::Alt, addr, false));
                                }
                            }
                        }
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
                            let mut d = debug_explore.lock().unwrap();
                            d.prflx_discovered = d.prflx_discovered.saturating_add(1);
                            if let Some(alt) = hub_explore.alt_endpoint() {
                                let ping = PunchPacket::ping(token, rand::random());
                                send_punch_to(&alt.punch, alt.kind, from, &ping);
                            }
                        }
                        match ev.pkt.kind {
                            PunchKind::Ping => {
                                let pong = PunchPacket::pong(token, ev.pkt.nonce, from);
                                hub_explore.punch.send_punch(from, &pong);
                                let ping = PunchPacket::ping(token, rand::random());
                                hub_explore.punch.send_punch(from, &ping);
                                if let Some(ref tx) = rev_req_tx {
                                    let _ = tx.try_send((RevSlot::Primary, from, true));
                                }
                            }
                            PunchKind::Pong | PunchKind::Ready => {
                                if let Some(ref tx) = rev_req_tx {
                                    let _ = tx.try_send((RevSlot::Primary, from, true));
                                }
                            }
                            PunchKind::AuxPing => {
                                let pong = PunchPacket::pong(token, ev.pkt.nonce, from);
                                hub_explore.punch.send_punch(from, &pong);
                                let ping = PunchPacket::ping(token, rand::random());
                                hub_explore.punch.send_punch(from, &ping);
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
                        if prflx_targets.lock().unwrap().len() < MAX_PRFLX_TARGETS
                            && known_targets.insert(from)
                        {
                            prflx_targets.lock().unwrap().insert(from);
                            punch_targets.insert(0, from);
                            let mut d = debug_explore.lock().unwrap();
                            d.prflx_discovered = d.prflx_discovered.saturating_add(1);
                            let ping = PunchPacket::ping(token, rand::random());
                            send_punch_to(&hub_explore.punch, hub_explore.primary_kind, from, &ping);
                        }
                        if let Some(alt) = hub_explore.alt_endpoint() {
                            match ev.pkt.kind {
                                PunchKind::Ping => {
                                    let pong = PunchPacket::pong(token, ev.pkt.nonce, from);
                                    alt.punch.send_punch(from, &pong);
                                    let ping = PunchPacket::ping(token, rand::random());
                                    alt.punch.send_punch(from, &ping);
                                    if let Some(ref tx) = rev_req_tx {
                                        let _ = tx.try_send((RevSlot::Alt, from, true));
                                    }
                                }
                                PunchKind::Pong | PunchKind::Ready => {
                                    if let Some(ref tx) = rev_req_tx {
                                        let _ = tx.try_send((RevSlot::Alt, from, true));
                                    }
                                }
                                PunchKind::AuxPing => {
                                    let pong = PunchPacket::pong(token, ev.pkt.nonce, from);
                                    alt.punch.send_punch(from, &pong);
                                    let ping = PunchPacket::ping(token, rand::random());
                                    alt.punch.send_punch(from, &ping);
                                }
                            }
                        }
                    }
                }
            }
        };

        tokio::pin!(spray_task);
        tokio::pin!(aux_probe_task);
        tokio::pin!(punch_driver);
        let mut spray_done = !should_spray;
        let mut aux_done = !should_probe;

        let _ = tokio::time::timeout(CONNECT_TIMEOUT, async {
            loop {
                tokio::select! {
                    () = &mut spray_task, if !spray_done => {
                        spray_done = true;
                    }
                    () = &mut aux_probe_task, if !aux_done => {
                        aux_done = true;
                    }
                    () = &mut punch_driver => {}
                }
            }
        })
        .await;
    }));

    let deadline = tokio::time::sleep(CONNECT_TIMEOUT);
    tokio::pin!(deadline);
    let mut extended = false;

    let first_arrived = Notify::new();
    let chosen = {
        let chosen_fut = chosen_with_leftovers(&mut cand_rx, &first_arrived);
        tokio::pin!(chosen_fut);
        loop {
            tokio::select! {
                () = first_arrived.notified(), if !extended => {
                    extended = true;
                    deadline.as_mut().reset(round_start + CONNECT_TIMEOUT + CHOOSE_OPEN_MARGIN);
                }
                () = &mut deadline => {
                    break None;
                }
                c = &mut chosen_fut => {
                    break c;
                }
            }
        }
    };

    let (win, first, leftovers) = chosen?;
    let peer_addr = canonical(win.conn.remote_address());
    let method = classify_host_method(&method_ctx, peer_addr, win.is_reverse, win.is_birthday);
    Some(EstablishedDirect {
        conn: win.conn,
        kind: win.kind,
        first,
        method,
        round_start,
        method_ctx: Some(method_ctx),
        _aux_ep: win.aux_ep,
        leftovers,
        arrived: Some(cand_rx),
        _offering: Some(offering),
        _expecting: Some(expecting),
        _arrived_fwd: Some(arrived_fwd),
        _rev_task: rev_task,
        _explore_task: Some(explore_task),
    })
}

struct CandidatePool(Vec<HostCandidate>);

impl Drop for CandidatePool {
    fn drop(&mut self) {
        for mut c in self.0.drain(..) {
            c.conn.close(0u32.into(), b"lost");
            drop(c.aux_ep.take());
        }
    }
}

async fn chosen_with_leftovers(
    arrived: &mut mpsc::Receiver<HostCandidate>,
    first_arrived: &Notify,
) -> Option<(HostCandidate, RecvStream, Vec<LeftoverDirect>)> {
    let mut opened = JoinSet::new();
    let mut pool = CandidatePool(Vec::new());
    let mut arrived_open = true;
    let mut notified_first = false;
    let winner = loop {
        tokio::select! {
            res = arrived.recv(), if arrived_open => {
                let Some(cand) = res else {
                    arrived_open = false;
                    continue;
                };
                if !notified_first {
                    notified_first = true;
                    first_arrived.notify_one();
                }
                let conn = cand.conn.clone();
                let conn_id = conn.stable_id();
                pool.0.push(cand);
                opened.spawn(async move {
                    let first = conn.accept_uni().await;
                    (conn_id, first)
                });
            }
            Some(r) = opened.join_next(), if !opened.is_empty() => {
                if let Ok((conn_id, Ok(first))) = r
                    && let Some(pos) = pool.0.iter().position(|c| c.conn.stable_id() == conn_id)
                {
                    let win = pool.0.swap_remove(pos);
                    break Some((win, first));
                }
            }
            else => break None,
        }
    };
    let (win, win_first) = winner?;

    let mut pre_accepted: HashMap<usize, RecvStream> = HashMap::new();
    while let Some(r) = opened.try_join_next() {
        if let Ok((id, Ok(s))) = r {
            pre_accepted.insert(id, s);
        }
    }
    drop(opened);

    let mut leftovers = Vec::new();
    for c in std::mem::take(&mut pool.0) {
        let pre = pre_accepted.remove(&c.conn.stable_id());
        leftovers.push(LeftoverDirect {
            conn: c.conn,
            kind: c.kind,
            is_reverse: c.is_reverse,
            is_birthday: c.is_birthday,
            pre,
            aux_ep: c.aux_ep,
        });
    }
    while let Ok(c) = arrived.try_recv() {
        leftovers.push(LeftoverDirect {
            conn: c.conn,
            kind: c.kind,
            is_reverse: c.is_reverse,
            is_birthday: c.is_birthday,
            pre: None,
            aux_ep: c.aux_ep,
        });
    }

    Some((win, win_first, leftovers))
}

async fn accept_secondary_control(
    conn: Connection,
    kind: PathKind,
    is_reverse: bool,
    is_birthday: bool,
    pre: Option<RecvStream>,
    aux_ep: Option<Endpoint>,
) -> Option<(Connection, PathKind, bool, bool, RecvStream, Option<Endpoint>)> {
    if let Some(s) = pre {
        return Some((conn, kind, is_reverse, is_birthday, s, aux_ep));
    }
    match conn.accept_uni().await {
        Ok(s) => Some((conn, kind, is_reverse, is_birthday, s, aux_ep)),
        Err(_) => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn close_dual_waiters(
    dual_window_open: &mut bool,
    arrived: &mut Option<mpsc::Receiver<HostCandidate>>,
    offering: &mut Option<Offering>,
    expecting: &mut Option<Expecting>,
    arrived_fwd: &mut Option<OwnedTask<()>>,
    rev_task: &mut Option<OwnedTask<()>>,
    explore_task: &mut Option<OwnedTask<()>>,
    method_ctx: &mut Option<HostMethodCtx>,
    secondary_waiters: &mut JoinSet<
        Option<(Connection, PathKind, bool, bool, RecvStream, Option<Endpoint>)>,
    >,
    pending_conns: &mut Vec<Connection>,
    keep_id: Option<usize>,
) {
    *dual_window_open = false;
    *arrived = None;
    *offering = None;
    *expecting = None;
    *arrived_fwd = None;
    *rev_task = None;
    *explore_task = None;
    *method_ctx = None;
    secondary_waiters.abort_all();
    for c in pending_conns.drain(..) {
        if Some(c.stable_id()) != keep_id {
            c.close(0u32.into(), b"lost");
        }
    }
}

async fn serve(s: &mut Session, round: &mut u32, mut est: EstablishedDirect) -> bool {
    let primary_conn = est.conn.clone();
    let primary_kind = est.kind;

    let mut primary_tasks: Vec<OwnedTask<()>> = Vec::new();
    primary_tasks.push(OwnedTask(tokio::spawn(accept_direct_via(
        primary_conn.clone(),
        s.session_id,
        s.feed.clone(),
        Some(est.first),
        Via::Direct,
    ))));
    match open_lane(&primary_conn, s.session_id, SessionLane::Control).await {
        Ok(send) => {
            primary_tasks.push(OwnedTask(tokio::spawn(s.paths.attach_slot(
                Via::Direct,
                primary_conn.clone(),
                send,
                primary_kind,
            ))));
        }
        Err(e) => {
            warn!(
                session_id = s.session_id,
                "can't open the direct lanes: {e:#}"
            );
            primary_conn.close(0u32.into(), b"lanes");
            for mut lo in est.leftovers.drain(..) {
                lo.conn.close(0u32.into(), b"closed");
                drop(lo.aux_ep.take());
            }
            return false;
        }
    }

    let mut primary_slot = Some(ActiveSlot {
        conn: primary_conn,
        kind: primary_kind,
        method: est.method,
        tasks: primary_tasks,
        _aux_ep: est._aux_ep.take(),
    });
    let mut alt_slot: Option<ActiveSlot> = None;
    let mut last_attached_via = Via::Direct;

    let mut sel = Selector::default();
    sel.prefer_direct = s.prefer_direct;
    sel.set_path_kind(Via::Direct, primary_kind);
    sel.set_present(Via::Direct, true);
    // 直连已接上，但还没有量过往返时延，媒体仍走中转。
    select_media(s, Via::Relay);
    let mut reported_direct = false;

    let mut dual_method = est.method;
    let mut dual_method_ctx = est.method_ctx.take();
    let mut arrived = est.arrived.take();
    let mut hold_offering = est._offering.take();
    let mut hold_expecting = est._expecting.take();
    let mut hold_arrived_fwd = est._arrived_fwd.take();
    let mut hold_rev_task = est._rev_task.take();
    let mut hold_explore_task = est._explore_task.take();

    // Monitor leftovers + arriving connections throughout the round's full exploration & dual-attach window.
    let mut secondary_waiters: JoinSet<
        Option<(Connection, PathKind, bool, bool, RecvStream, Option<Endpoint>)>,
    > = JoinSet::new();
    let mut pending_conns: Vec<Connection> = Vec::new();
    for lo in est.leftovers.drain(..) {
        pending_conns.push(lo.conn.clone());
        secondary_waiters.spawn(accept_secondary_control(
            lo.conn,
            lo.kind,
            lo.is_reverse,
            lo.is_birthday,
            lo.pre,
            lo.aux_ep,
        ));
    }
    let init_deadline =
        (est.round_start + ROUND_FINALIZE_WINDOW).max(Instant::now() + MIN_DUAL_ATTACH_TAIL);
    let dual_deadline = tokio::time::sleep_until(init_deadline);
    tokio::pin!(dual_deadline);
    let mut dual_window_open = arrived.is_some() || !pending_conns.is_empty();

    let mut manual = false;
    let mut last_request: Option<Instant> = None;
    let mut upgrade_step = 0usize;
    let initially_slow = (primary_kind == PathKind::System && s.link.hub.alt_endpoint().is_some())
        || best_direct_score(&sel, primary_slot.as_ref(), alt_slot.as_ref())
            .is_none_or(|cost| cost >= UPGRADE_HIGH_RTT_MS);
    let upgrade_timer = tokio::time::sleep(upgrade_delay(0, initially_slow));
    tokio::pin!(upgrade_timer);
    let mut upgrade_ans_tx: Option<mpsc::Sender<DirectOffer>> = None;
    let mut upgrade_rx: Option<oneshot::Receiver<Option<EstablishedDirect>>> = None;
    let mut _upgrade_task: Option<OwnedTask<()>> = None;

    let mut broken = s.paths.broken();
    let mut tick = tokio::time::interval(PROBE_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut sent_probes = std::collections::VecDeque::with_capacity(16);
    loop {
        if primary_slot.is_none() && alt_slot.is_none() && !dual_window_open {
            break;
        }

        let switch = tokio::select! {
            () = &mut dual_deadline, if dual_window_open => {
                close_dual_waiters(
                    &mut dual_window_open,
                    &mut arrived,
                    &mut hold_offering,
                    &mut hold_expecting,
                    &mut hold_arrived_fwd,
                    &mut hold_rev_task,
                    &mut hold_explore_task,
                    &mut dual_method_ctx,
                    &mut secondary_waiters,
                    &mut pending_conns,
                    None,
                );
                save_best_host_hint(
                    &s.link.hub,
                    &s.peer_key,
                    &sel,
                    primary_slot.as_ref(),
                    alt_slot.as_ref(),
                );
                None
            }
            Some(cand) = async {
                match arrived.as_mut() {
                    Some(rx) if dual_window_open => rx.recv().await,
                    _ => std::future::pending().await,
                }
            } => {
                pending_conns.push(cand.conn.clone());
                secondary_waiters.spawn(accept_secondary_control(
                    cand.conn,
                    cand.kind,
                    cand.is_reverse,
                    cand.is_birthday,
                    None,
                    cand.aux_ep,
                ));
                None
            }
            Some(res) = secondary_waiters.join_next(), if dual_window_open && !secondary_waiters.is_empty() => {
                if let Ok(Some((conn2, kind2, is_rev2, is_bday2, first2, aux_ep2))) = res {
                    let conn2_id = conn2.stable_id();
                    pending_conns.retain(|c| c.stable_id() != conn2_id);
                    if already_attached(&primary_slot, &alt_slot, kind2, conn2.remote_address()) {
                        debug!(peer = %conn2.remote_address(), "ignored duplicate standby endpoint");
                        conn2.close(0u32.into(), b"duplicate endpoint");
                        continue;
                    }
                    let via2 = if alt_slot.is_none() {
                        Via::DirectAlt
                    } else if primary_slot.is_none() {
                        Via::Direct
                    } else if primary_slot
                        .as_ref()
                        .is_some_and(|p| p.conn.close_reason().is_some())
                    {
                        Via::Direct
                    } else if alt_slot
                        .as_ref()
                        .is_some_and(|a| a.conn.close_reason().is_some())
                    {
                        Via::DirectAlt
                    } else if last_attached_via == Via::DirectAlt {
                        Via::Direct
                    } else {
                        Via::DirectAlt
                    };
                    let method2 = dual_method_ctx
                        .as_ref()
                        .map(|ctx| {
                            classify_host_method(
                                ctx,
                                canonical(conn2.remote_address()),
                                is_rev2,
                                is_bday2,
                            )
                        })
                        .unwrap_or(dual_method);
                    match open_lane(&conn2, s.session_id, SessionLane::Control).await {
                        Ok(send2) => {
                            let old = match via2 {
                                Via::Direct => primary_slot.take(),
                                Via::DirectAlt => alt_slot.take(),
                                Via::Relay => unreachable!(),
                            };
                            if let Some(mut old_slot) = old {
                                s.paths.detach_slot(via2);
                                old_slot.tasks.clear();
                                old_slot.conn.close(0u32.into(), b"replaced");
                                drop(old_slot._aux_ep.take());
                            }
                            info!(
                                session_id = s.session_id,
                                slot = ?via2,
                                peer = %conn2.remote_address(),
                                kind = kind2.label(),
                                method = method2,
                                "secondary direct path attached"
                            );
                            let mut tasks2 = Vec::new();
                            tasks2.push(OwnedTask(tokio::spawn(accept_direct_via(
                                conn2.clone(),
                                s.session_id,
                                s.feed.clone(),
                                Some(first2),
                                via2,
                            ))));
                            tasks2.push(OwnedTask(tokio::spawn(s.paths.attach_slot(
                                via2,
                                conn2.clone(),
                                send2,
                                kind2,
                            ))));
                            let slot = ActiveSlot {
                                conn: conn2,
                                kind: kind2,
                                method: method2,
                                tasks: tasks2,
                                _aux_ep: aux_ep2,
                            };
                            match via2 {
                                Via::Direct => primary_slot = Some(slot),
                                Via::DirectAlt => alt_slot = Some(slot),
                                Via::Relay => unreachable!(),
                            }
                            last_attached_via = via2;
                            let now = Instant::now();
                            let sw = if sel.media() == via2 {
                                sel.broken_via(via2, now)
                            } else {
                                None
                            };
                            sel.reset_slot(via2, kind2);
                            update_host_debug(&s.debug, &s.paths, &sel, now);
                            sw
                        }
                        Err(_) => {
                            conn2.close(0u32.into(), b"lanes");
                            drop(aux_ep2);
                            None
                        }
                    }
                } else {
                    None
                }
            }
            ans = s.answers.recv() => {
                let Some(ans) = ans else {
                    break;
                };
                if manual_request(&ans) {
                    if upgrade_rx.is_none() && last_request.is_none_or(|t| t.elapsed() >= Duration::from_secs(15)) {
                        last_request = Some(Instant::now());
                        manual = true;
                        upgrade_timer.as_mut().reset(Instant::now());
                    }
                } else if let Some(ref tx) = upgrade_ans_tx {
                    let _ = tx.try_send(ans);
                }
                None
            }
            () = &mut upgrade_timer, if !dual_window_open && upgrade_rx.is_none() => {
                // A local bypass can terminate on the peer's system/TUN endpoint.
                // Keep exploring a missing second transport, with bounded backoff.
                let missing_pair = s.link.hub.alt_endpoint().is_some()
                    && !matches!((&primary_slot, &alt_slot), (Some(p), Some(a)) if p.kind != a.kind);
                let best_score = best_direct_score(&sel, primary_slot.as_ref(), alt_slot.as_ref());
                let degraded = best_score.is_none_or(|cost| cost >= UPGRADE_HIGH_RTT_MS);
                if std::mem::take(&mut manual) || missing_pair || degraded {
                    debug!(session_id = s.session_id, missing_pair, ?best_score, "retrying direct path exploration");
                    *round += 1;
                    let up_round = *round;
                    let (ans_tx, mut ans_rx) = mpsc::channel::<DirectOffer>(8);
                    let (done_tx, done_rx) = oneshot::channel();
                    upgrade_ans_tx = Some(ans_tx);
                    upgrade_rx = Some(done_rx);

                    let hub = s.link.hub.clone();
                    let peer_key = s.peer_key;
                    let observed = s.link.observed;
                    let session_id = s.session_id;
                    let out = s.out.clone();
                    let debug = s.debug.clone();
                    _upgrade_task = Some(OwnedTask(tokio::spawn(async move {
                        let (hub, _listener) = hub.recovery_round(up_round, degraded || missing_pair).await;
                        let (p_nat, a_nat, up_ours) =
                            gather_host_nat_and_candidates(&hub, observed, up_round).await;
                        let alt_kind = hub.alt_endpoint().map(|a| a.kind);
                        let eff_nat = select_effective_nat(
                            hub.primary_kind,
                            &p_nat,
                            alt_kind,
                            a_nat.as_ref(),
                        );
                        let disp_obs = select_display_observed(
                            hub.primary_kind,
                            &p_nat,
                            alt_kind,
                            a_nat.as_ref(),
                        );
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
                        }
                        debug!(
                            session_id,
                            round = up_round,
                            nat = ?eff_nat.kind,
                            ?up_ours,
                            "offering background direct path upgrade"
                        );
                        let offering = hub.offering();
                        let offer = DirectOffer {
                            round: up_round,
                            addrs: up_ours.clone(),
                            cert: hub.cert.fingerprint,
                            nat: eff_nat.to_wire(),
                        };
                        if out.send(&HostMsg::Direct(offer)).is_err() {
                            drop(offering);
                            let _ = done_tx.send(None);
                            return;
                        }
                        let up_est = establish(
                            &hub,
                            &peer_key,
                            session_id,
                            &mut ans_rx,
                            &debug,
                            up_round,
                            eff_nat,
                            &up_ours,
                            offering,
                        )
                        .await;
                        let _ = done_tx.send(up_est);
                    })));
                } else {
                    upgrade_step = 0;
                    upgrade_timer.as_mut().reset(Instant::now() + UPGRADE_BACKOFF[0]);
                }
                None
            }
            res = async {
                match upgrade_rx.as_mut() {
                    Some(rx) => rx.await,
                    None => std::future::pending().await,
                }
            } => {
                upgrade_rx = None;
                upgrade_ans_tx = None;
                _upgrade_task = None;
                s.debug.lock().unwrap().round = *round;

                let mut attached = false;
                if let Ok(Some(mut est_up)) = res {
                    let target_via = match (&primary_slot, &alt_slot) {
                        (None, _) => Some(Via::Direct),
                        (_, None) => Some(Via::DirectAlt),
                        (Some(p), Some(a)) => {
                            // The controller has already qualified this candidate. Replace
                            // its closed counterpart first, otherwise protect live media.
                            let via = if p.conn.close_reason().is_some() {
                                Via::Direct
                            } else if a.conn.close_reason().is_some() {
                                Via::DirectAlt
                            } else {
                                match sel.media() {
                                    Via::Direct => Via::DirectAlt,
                                    Via::DirectAlt => Via::Direct,
                                    Via::Relay if slot_cost(&sel, Via::Direct, p) >= slot_cost(&sel, Via::DirectAlt, a) => Via::Direct,
                                    Via::Relay => Via::DirectAlt,
                                }
                            };
                            Some(via)
                        }
                    };
                    let target_via = target_via.filter(|_| !already_attached(
                        &primary_slot, &alt_slot, est_up.kind, est_up.conn.remote_address(),
                    ));
                    if let Some(via) = target_via {
                        match open_lane(&est_up.conn, s.session_id, SessionLane::Control).await {
                            Ok(send) => {
                                let old = match via {
                                    Via::Direct => primary_slot.take(),
                                    Via::DirectAlt => alt_slot.take(),
                                    Via::Relay => unreachable!(),
                                };
                                if let Some(mut old_slot) = old {
                                    s.paths.detach_slot(via);
                                    old_slot.tasks.clear();
                                    old_slot.conn.close(0u32.into(), b"upgraded");
                                    drop(old_slot._aux_ep.take());
                                }
                                info!(
                                    session_id = s.session_id,
                                    slot = ?via,
                                    peer = %est_up.conn.remote_address(),
                                    kind = est_up.kind.label(),
                                    method = est_up.method,
                                    "background direct upgrade attached"
                                );
                                let up_conn = est_up.conn.clone();
                                let up_kind = est_up.kind;
                                let up_method = est_up.method;
                                let tasks = vec![
                                    OwnedTask(tokio::spawn(accept_direct_via(
                                        up_conn.clone(),
                                        s.session_id,
                                        s.feed.clone(),
                                        Some(est_up.first),
                                        via,
                                    ))),
                                    OwnedTask(tokio::spawn(s.paths.attach_slot(
                                        via,
                                        up_conn.clone(),
                                        send,
                                        up_kind,
                                    ))),
                                ];
                                let new_slot = ActiveSlot {
                                    conn: up_conn,
                                    kind: up_kind,
                                    method: up_method,
                                    tasks,
                                    _aux_ep: est_up._aux_ep.take(),
                                };
                                match via {
                                    Via::Direct => primary_slot = Some(new_slot),
                                    Via::DirectAlt => alt_slot = Some(new_slot),
                                    Via::Relay => unreachable!(),
                                }
                                last_attached_via = via;
                                sel.reset_slot(via, up_kind);
                                attached = true;

                                if primary_slot.is_some() && alt_slot.is_some() {
                                    for mut lo in est_up.leftovers.drain(..) {
                                        lo.conn.close(0u32.into(), b"lost");
                                        drop(lo.aux_ep.take());
                                    }
                                    est_up.arrived = None;
                                    est_up._offering = None;
                                    est_up._expecting = None;
                                    est_up._arrived_fwd = None;
                                    est_up._rev_task = None;
                                    est_up._explore_task = None;
                                    est_up.method_ctx = None;
                                } else {
                                    dual_method = up_method;
                                    dual_method_ctx = est_up.method_ctx.take();
                                    for lo in est_up.leftovers.drain(..) {
                                        pending_conns.push(lo.conn.clone());
                                        secondary_waiters.spawn(accept_secondary_control(
                                            lo.conn,
                                            lo.kind,
                                            lo.is_reverse,
                                            lo.is_birthday,
                                            lo.pre,
                                            lo.aux_ep,
                                        ));
                                    }
                                    arrived = est_up.arrived.take();
                                    hold_offering = est_up._offering.take();
                                    hold_expecting = est_up._expecting.take();
                                    hold_arrived_fwd = est_up._arrived_fwd.take();
                                    hold_rev_task = est_up._rev_task.take();
                                    hold_explore_task = est_up._explore_task.take();
                                    dual_window_open =
                                        arrived.is_some() || !pending_conns.is_empty();
                                    if dual_window_open {
                                        let up_deadline = (est_up.round_start + ROUND_FINALIZE_WINDOW)
                                            .max(Instant::now() + MIN_DUAL_ATTACH_TAIL);
                                        dual_deadline.as_mut().reset(up_deadline);
                                    }
                                }

                                let now = Instant::now();
                                if up_kind == PathKind::PhysicalBypass || via == Via::Direct {
                                    s.debug.lock().unwrap().direct_method =
                                        Some(up_method.to_string());
                                }
                                update_host_debug(&s.debug, &s.paths, &sel, now);
                            }
                            Err(_) => {
                                est_up.conn.close(0u32.into(), b"lanes");
                                drop(est_up._aux_ep.take());
                                for mut lo in est_up.leftovers.drain(..) {
                                    lo.conn.close(0u32.into(), b"lost");
                                    drop(lo.aux_ep.take());
                                }
                            }
                        }
                    } else {
                        est_up.conn.close(0u32.into(), b"lost");
                        drop(est_up._aux_ep.take());
                        for mut lo in est_up.leftovers.drain(..) {
                            lo.conn.close(0u32.into(), b"lost");
                            drop(lo.aux_ep.take());
                        }
                    }
                }

                if attached && !dual_window_open {
                    save_best_host_hint(
                        &s.link.hub,
                        &s.peer_key,
                        &sel,
                        primary_slot.as_ref(),
                        alt_slot.as_ref(),
                    );
                }

                if attached
                    && primary_slot.is_some() && alt_slot.is_some()
                    && best_direct_score(&sel, primary_slot.as_ref(), alt_slot.as_ref())
                        .is_some_and(|cost| cost < UPGRADE_HIGH_RTT_MS)
                {
                    upgrade_step = 0;
                } else {
                    upgrade_step = (upgrade_step + 1).min(UPGRADE_BACKOFF.len() - 1);
                }
                let slow = best_direct_score(&sel, primary_slot.as_ref(), alt_slot.as_ref())
                    .is_none_or(|cost| cost >= UPGRADE_HIGH_RTT_MS);
                // A single system path can sit just below the 150 ms threshold.
                // Keep trying the missing transport promptly, then back off.
                let missing_physical = s.link.hub.alt_endpoint().is_some()
                    && primary_slot.iter().chain(alt_slot.iter()).all(|slot| slot.kind == PathKind::System);
                let delay = upgrade_delay(upgrade_step, slow || missing_physical);
                info!(
                    session_id = s.session_id,
                    round = *round,
                    attached,
                    degraded = slow,
                    missing_physical,
                    retry_delay_ms = delay.as_millis() as u64,
                    "direct recovery round finished"
                );
                upgrade_timer.as_mut().reset(Instant::now() + delay);
                None
            }
            _ = tick.tick() => {
                let now = Instant::now();
                let t = now_us();
                if sent_probes.len() == 16 {
                    sent_probes.pop_front();
                }
                sent_probes.push_back(t);
                let probe = HostDatagram::Probe { t };
                s.datagrams.send_on(Via::Relay, &probe);
                sel.on_probe_sent(Via::Relay, t, now);
                if primary_slot.is_some() {
                    s.datagrams.send_on(Via::Direct, &probe);
                    sel.on_probe_sent(Via::Direct, t, now);
                }
                if alt_slot.is_some() {
                    s.datagrams.send_on(Via::DirectAlt, &probe);
                    sel.on_probe_sent(Via::DirectAlt, t, now);
                }
                let sw = sel.decide(now);
                update_host_debug(&s.debug, &s.paths, &sel, now);
                sw
            }
            e = s.echoes.recv() => {
                let Some((via, t)) = e else { break };
                let now_probe = now_us();
                let Some(rtt_us) = now_probe.checked_sub(t).filter(|&d| d <= 30_000_000) else {
                    continue;
                };
                if !sent_probes.contains(&t) {
                    continue;
                }
                let rtt = rtt_us as f64 / 1000.0;
                let now = Instant::now();
                sel.on_probe_echo(via, t, rtt, now);
                update_host_debug(&s.debug, &s.paths, &sel, now);
                None
            }
            r = broken.changed() => {
                if r.is_err() {
                    break;
                }
                let broken_via = broken.borrow_and_update().1;
                match broken_via {
                    Some(v) if v.is_direct() => sel.broken_via(v, Instant::now()),
                    _ => Some(sel.broken(Instant::now())),
                }
            }
            e = async {
                match primary_slot.as_ref() {
                    Some(p) => p.conn.closed().await,
                    None => std::future::pending().await,
                }
            } => {
                info!(session_id = s.session_id, "primary direct path closed: {e}");
                if let Some(mut p) = primary_slot.take() {
                    p.tasks.clear();
                    drop(p._aux_ep.take());
                }
                s.paths.detach_slot(Via::Direct);
                let now = Instant::now();
                let sw = sel.broken_via(Via::Direct, now);
                update_host_debug(&s.debug, &s.paths, &sel, now);
                upgrade_step = 0;
                upgrade_timer.as_mut().reset(now + UPGRADE_BACKOFF[0]);
                sw
            }
            e = async {
                match alt_slot.as_ref() {
                    Some(a) => a.conn.closed().await,
                    None => std::future::pending().await,
                }
            } => {
                info!(session_id = s.session_id, "secondary direct path closed: {e}");
                if let Some(mut a) = alt_slot.take() {
                    a.tasks.clear();
                    drop(a._aux_ep.take());
                }
                s.paths.detach_slot(Via::DirectAlt);
                let now = Instant::now();
                let sw = sel.broken_via(Via::DirectAlt, now);
                update_host_debug(&s.debug, &s.paths, &sel, now);
                upgrade_step = 0;
                upgrade_timer.as_mut().reset(now + UPGRADE_BACKOFF[0]);
                sw
            }
        };

        if let Some(sw) = switch {
            info!(
                session_id = s.session_id,
                to = ?sw.to,
                lost = sw.lost,
                relay_ms = ?sel.rtt(Via::Relay),
                direct_ms = ?sel.rtt(Via::Direct),
                alt_ms = ?sel.rtt(Via::DirectAlt),
                "video and audio switch paths"
            );
            apply(s, sw);
            reported_direct = s.paths.media_is_direct();
            let active_method = match sw.to {
                Via::Direct => primary_slot.as_ref().map(|p| p.method),
                Via::DirectAlt => alt_slot.as_ref().map(|a| a.method),
                Via::Relay => None,
            };
            if let Some(m) = active_method {
                s.debug.lock().unwrap().direct_method = Some(m.to_string());
            }
            update_host_debug(&s.debug, &s.paths, &sel, Instant::now());
            if sw.to.is_direct() && !dual_window_open {
                save_best_host_hint(
                    &s.link.hub,
                    &s.peer_key,
                    &sel,
                    primary_slot.as_ref(),
                    alt_slot.as_ref(),
                );
            }
        } else {
            let now_direct = s.paths.media_is_direct();
            if reported_direct != now_direct {
                let _ = s.out.send(&HostMsg::MediaPath { direct: now_direct });
                reported_direct = now_direct;
            }
        }
    }

    _upgrade_task = None;
    close_dual_waiters(
        &mut dual_window_open,
        &mut arrived,
        &mut hold_offering,
        &mut hold_expecting,
        &mut hold_arrived_fwd,
        &mut hold_rev_task,
        &mut hold_explore_task,
        &mut dual_method_ctx,
        &mut secondary_waiters,
        &mut pending_conns,
        None,
    );
    if sel.media().is_direct() || reported_direct {
        apply(
            s,
            Switch {
                to: Via::Relay,
                lost: true,
            },
        );
    }
    s.paths.detach();
    if let Some(mut p) = primary_slot.take() {
        p.tasks.clear();
        p.conn.close(0u32.into(), b"closed");
        drop(p._aux_ep.take());
    }
    if let Some(mut a) = alt_slot.take() {
        a.tasks.clear();
        a.conn.close(0u32.into(), b"closed");
        drop(a._aux_ep.take());
    }
    true
}

fn save_best_host_hint(
    hub: &DirectHub,
    peer_key: &[u8; 32],
    sel: &Selector,
    primary_slot: Option<&ActiveSlot>,
    alt_slot: Option<&ActiveSlot>,
) {
    let chosen = match sel.media() {
        Via::Direct => primary_slot
            .map(|sl| (Via::Direct, sl))
            .or_else(|| alt_slot.map(|sl| (Via::DirectAlt, sl))),
        Via::DirectAlt => alt_slot
            .map(|sl| (Via::DirectAlt, sl))
            .or_else(|| primary_slot.map(|sl| (Via::Direct, sl))),
        Via::Relay => match (primary_slot, alt_slot) {
            (Some(p), Some(a)) => {
                if slot_cost(sel, Via::Direct, p) <= slot_cost(sel, Via::DirectAlt, a) {
                    Some((Via::Direct, p))
                } else {
                    Some((Via::DirectAlt, a))
                }
            }
            (Some(p), None) => Some((Via::Direct, p)),
            (None, Some(a)) => Some((Via::DirectAlt, a)),
            (None, None) => None,
        },
    };
    if let Some((via, sl)) = chosen {
        let rtt_ms = sel
            .rtt(via)
            .unwrap_or_else(|| (sl.conn.rtt().as_secs_f64() * 1000.0).max(0.1));
        hub.direct_hints().save(
            peer_key,
            DirectPathHint::new(sl.kind, sl.conn.remote_address(), sl.method, rtt_ms),
        );
    }
}

fn slot_cost(sel: &Selector, via: Via, slot: &ActiveSlot) -> f64 {
    sel.score_ms(via, Instant::now())
        .unwrap_or_else(|| super::select::connection_score(&slot.conn))
}

fn best_direct_score(
    sel: &Selector,
    primary: Option<&ActiveSlot>,
    alt: Option<&ActiveSlot>,
) -> Option<f64> {
    [primary.map(|p| slot_cost(sel, Via::Direct, p)),
     alt.map(|a| slot_cost(sel, Via::DirectAlt, a))]
        .into_iter().flatten().reduce(f64::min)
}

fn update_host_debug(
    debug: &Mutex<HostDirectState>,
    paths: &Paths,
    sel: &Selector,
    now: Instant,
) {
    let (active_via, standby_via) = match paths.active_direct_via() {
        Some(Via::DirectAlt) => (Via::DirectAlt, Via::Direct),
        _ => (Via::Direct, Via::DirectAlt),
    };
    let mut d = debug.lock().unwrap();
    d.selector_relay_rtt_ms = sel.rtt(Via::Relay);
    d.selector_direct_rtt_ms = sel.rtt(active_via);
    d.selector_alt_direct_rtt_ms = sel.rtt(standby_via);
    d.selector_relay_score_ms = sel.score_ms(Via::Relay, now);
    d.selector_direct_score_ms = sel.score_ms(active_via, now);
    d.selector_alt_direct_score_ms = sel.score_ms(standby_via, now);
    d.media_path = if sel.media().is_direct() {
        "direct".into()
    } else {
        "relay".into()
    };
    if let Some(conn) = paths.direct() {
        d.direct_peer_addr = Some(canonical_addr(conn.remote_address()));
    }
    d.active_direct_kind = paths.active_direct_kind().map(|k| k.label().to_string());
    if let Some((alt_conn, alt_kind)) = paths.alt_direct() {
        d.alt_direct_peer_addr = Some(canonical_addr(alt_conn.remote_address()));
        d.alt_direct_kind = Some(alt_kind.label().to_string());
    } else {
        d.alt_direct_peer_addr = None;
        d.alt_direct_kind = None;
    }
}

fn select_media(s: &Session, via: Via) {
    let direct = s.paths.set_media(via);
    let _ = s.out.send(&HostMsg::MediaPath { direct });
}

fn apply(s: &Session, sw: Switch) {
    select_media(s, sw.to);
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
        let (tx, mut arrived) = mpsc::channel(2);
        tokio::spawn(async move {
            tx.send(HostCandidate {
                conn: first,
                kind: PathKind::System,
                is_reverse: false,
                is_birthday: false,
                aux_ep: None,
            })
            .await
            .unwrap();
            tx.send(HostCandidate {
                conn: second,
                kind: PathKind::System,
                is_reverse: false,
                is_birthday: false,
                aux_ep: None,
            })
            .await
            .unwrap();
        });
        let controller = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let mut lane = picked.open_uni().await.unwrap();
            lane.write_all(b"lane").await.unwrap();
            lane
        };
        let first_arrived = Notify::new();
        let (got, _lane) = tokio::join!(
            tokio::time::timeout(
                Duration::from_secs(5),
                chosen_with_leftovers(&mut arrived, &first_arrived)
            ),
            controller
        );
        let (win, mut stream, _leftovers) = got.unwrap().unwrap();
        assert_eq!(win.conn.stable_id(), want);
        let mut b = [0u8; 4];
        stream.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"lane");
    }

    #[tokio::test]
    async fn no_connection_no_choice() {
        let (tx, mut arrived) = mpsc::channel::<HostCandidate>(1);
        drop(tx);
        let first_arrived = Notify::new();
        assert!(chosen_with_leftovers(&mut arrived, &first_arrived)
            .await
            .is_none());
    }

    #[test]
    fn degraded_retries_accelerate_then_back_off() {
        assert_eq!(RETRY_AFTER_FAILURE, [Duration::from_secs(1), Duration::from_secs(3)]);
        for (step, normal) in UPGRADE_BACKOFF.into_iter().enumerate() {
            assert_eq!(upgrade_delay(step, false), normal);
            assert!(upgrade_delay(step, true) <= normal);
        }
        assert_eq!(upgrade_delay(0, true), Duration::from_secs(1));
        assert_eq!(upgrade_delay(1, true), Duration::from_secs(2));
        assert_eq!(upgrade_delay(2, true), Duration::from_secs(5));
        assert_eq!(upgrade_delay(3, true), Duration::from_secs(12));
    }

    #[test]
    fn host_birthday_role_mirrors_controller_for_all_nat_pairs() {
        assert_eq!(
            select_host_birthday_role(NatKind::Unknown, NatKind::Unknown, 1, false),
            BirthdayRole::None
        );
        assert_eq!(
            select_host_birthday_role(NatKind::Unknown, NatKind::Unknown, 1, true),
            BirthdayRole::Both
        );
        assert_eq!(
            select_host_birthday_role(NatKind::Cone, NatKind::Unknown, 1, true),
            BirthdayRole::SprayAsCone
        );
        assert_eq!(
            select_host_birthday_role(NatKind::Unknown, NatKind::Unknown, 2, false),
            BirthdayRole::Both
        );
        assert_eq!(
            select_host_birthday_role(NatKind::Unknown, NatKind::Cone, 2, false),
            BirthdayRole::ProbeAsSymmetric
        );
        assert_eq!(
            select_host_birthday_role(NatKind::Cone, NatKind::Unknown, 2, false),
            BirthdayRole::SprayAsCone
        );
    }

    #[tokio::test]
    async fn update_host_debug_aligns_selector_slots_when_media_on_direct_alt() {
        let (relay, _relay_peer) = quic_pair().await;
        let (d0, _d0_peer) = quic_pair().await;
        let (d1, _d1_peer) = quic_pair().await;
        let paths = Paths::new(relay);

        let m0 = tokio::spawn(paths.attach_slot(
            Via::Direct,
            d0.clone(),
            d0.open_uni().await.unwrap(),
            PathKind::System,
        ));
        let m1 = tokio::spawn(paths.attach_slot(
            Via::DirectAlt,
            d1.clone(),
            d1.open_uni().await.unwrap(),
            PathKind::PhysicalBypass,
        ));

        let mut sel = Selector::default();
        sel.set_path_kind(Via::Direct, PathKind::System);
        sel.set_path_kind(Via::DirectAlt, PathKind::PhysicalBypass);
        let mut now = Instant::now();
        for _ in 0..4 {
            now += PROBE_EVERY;
            sel.sample(Via::Relay, 250.0, now);
            sel.sample(Via::Direct, 190.0, now);
            sel.sample(Via::DirectAlt, 25.0, now);
            if let Some(sw) = sel.decide(now) {
                paths.set_media(sw.to);
            }
        }
        assert_eq!(sel.media(), Via::DirectAlt);
        assert_eq!(paths.active_direct_via(), Some(Via::DirectAlt));

        let dbg = Mutex::new(HostDirectState::default());
        update_host_debug(&dbg, &paths, &sel, now);
        let state = dbg.lock().unwrap().clone();
        assert_eq!(state.active_direct_kind.as_deref(), Some("physical_bypass"));
        assert_eq!(state.alt_direct_kind.as_deref(), Some("system"));
        assert_eq!(state.selector_direct_rtt_ms, Some(25.0));
        assert_eq!(state.selector_alt_direct_rtt_ms, Some(190.0));
        assert_eq!(state.selector_direct_score_ms, Some(25.0));
        assert_eq!(state.selector_alt_direct_score_ms, Some(190.0));

        m0.abort();
        m1.abort();
    }
}
