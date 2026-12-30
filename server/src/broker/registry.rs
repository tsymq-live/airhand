use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airhand_link::wire::read_msg;
use airhand_proto::handshake::MAX_MSG;
use airhand_proto::signal::{
    AccountInfo, ClientMsg, ConnectError, NodeLatency, Peer, Reclaim, ResumeToken, ServerMsg,
    SessionGrant, WakeNetwork,
};
use airhand_proto::{CODE_MAX, CODE_MIN, MAX_SIGNAL_MSG};
use anyhow::{Result, bail};
use quinn::{RecvStream, VarInt};
use rand::Rng;
use tracing::{debug, info, warn};

use super::limits::{FAIL_LIMIT, SlotGuard, limiter_key, registration_key};
use super::relay::Session;
use super::throttle::SessionThrottle;
use super::tokens::{Secrets, ct_eq};
use super::{Broker, OnlineDeviceLive, OnlineHostSnapshot, SignalTx, close};
use crate::codes::{Barrier, Owner, RETIRED_HOLD};
use crate::store::{NewConnectionLog, now_secs};

pub(super) const RESERVE_TTL: Duration = Duration::from_secs(10 * 60);

pub(super) const MAX_WAITING: usize = 32;

const LATENCY_STALE: Duration = Duration::from_secs(15 * 60);
const QUIC_AUTH_WINDOW: Duration = Duration::from_secs(60);
const QUIC_AUTH_LIMIT: usize = 10;

fn allow_quic_auth(attempts: &mut VecDeque<Instant>) -> bool {
    let now = Instant::now();
    while attempts
        .front()
        .is_some_and(|t| now.saturating_duration_since(*t) >= QUIC_AUTH_WINDOW)
    {
        attempts.pop_front();
    }
    if attempts.len() >= QUIC_AUTH_LIMIT {
        return false;
    }
    attempts.push_back(now);
    true
}

#[derive(Clone)]
pub(super) struct HostAccount {
    pub(super) user_id: String,
    pub(super) username: String,
    pub(super) device_id: String,
    pub(super) preferred_node_id: Option<String>,
}

#[derive(Clone)]
pub(super) struct CtrlAccount {
    pub(super) user_id: String,
    pub(super) username: String,
    pub(super) session_id: String,
}

pub(super) struct ControllerConn {
    pub(super) conn_id: u64,
    pub(super) session_id: String,
    pub(super) state: Arc<Mutex<Option<CtrlAccount>>>,
    pub(super) tx: SignalTx,
}

#[derive(Default)]
struct WakeRelay {
    networks: Vec<WakeNetwork>,
    reported: Option<Instant>,
    last_request: Option<Instant>,
    pending: Option<(u64, tokio::sync::oneshot::Sender<bool>)>,
}

impl WakeRelay {
    fn matches(&self, target: &WakeNetwork) -> bool {
        target.valid()
            && target.mac.is_some()
            && self
                .reported
                .is_some_and(|at| at.elapsed() < Duration::from_secs(220))
            && self.networks.iter().any(|n| n.lan == target.lan)
    }
}

pub(super) struct HostEntry {
    wake: WakeRelay,
    conn_id: u64,
    pub(super) ready: bool,
    secrets: Secrets,
    pub(super) released: bool,
    name: String,
    os: String,
    host_key: Option<String>,
    account: Option<HostAccount>,
    latencies: HashMap<String, (NodeLatency, Instant)>,
    tx: SignalTx,
    conn: quinn::Connection,
    sessions: Arc<AtomicUsize>,
}

pub(super) struct Reserved {
    secrets: Secrets,
    until: Instant,
}

pub(super) struct Waiter {
    conn_id: u64,
    tx: SignalTx,
}

struct Ctrl<'a> {
    conn_id: u64,
    ip: IpAddr,
    peer: SocketAddr,
    name: &'a str,
    account: Option<CtrlAccount>,
    tx: &'a SignalTx,
    latencies: HashMap<String, NodeLatency>,
    preferred_node: Option<String>,
}

fn observed(conn: &quinn::Connection) -> SocketAddr {
    let a = conn.remote_address();
    SocketAddr::new(a.ip().to_canonical(), a.port())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Denied {
    Unknown,
    Offline,
    Revoked,
    Limited,
    Flooding,
    Busy,
    GuestDisabled,
    NoRelay,
    SessionLimitReached,
}

impl Denied {
    fn describe(self) -> &'static str {
        match self {
            Denied::Unknown => {
                "no host with this code is online (or it isn't ready yet); counted as a wrong guess"
            }
            Denied::Offline => "the host is offline; the controller waits for it to come back",
            Denied::Revoked => {
                "the controller's reconnect token isn't valid for this code (any more)"
            }
            Denied::Limited => "too many wrong codes from this network",
            Denied::Flooding => {
                "too many sessions requested to this host from this network in the last minute"
            }
            Denied::Busy => "the host already has as many sessions as it allows",
            Denied::GuestDisabled => "server policy disables pure guest-to-guest relay connections",
            Denied::NoRelay => "no healthy relay node available to serve this session",
            Denied::SessionLimitReached => "subscription concurrent session limit reached",
        }
    }

    fn error(self) -> ConnectError {
        match self {
            Denied::Unknown => ConnectError::NotFound,
            Denied::Offline => ConnectError::Offline,
            Denied::Revoked => ConnectError::Revoked,
            Denied::Limited | Denied::Flooding => ConnectError::RateLimited,
            Denied::Busy => ConnectError::Busy,
            Denied::GuestDisabled => ConnectError::GuestRelayDisabled,
            Denied::NoRelay => ConnectError::NoRelayAvailable,
            Denied::SessionLimitReached => ConnectError::SessionLimitReached,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    Limited,
    Exhausted,
}

impl Refused {
    fn reason(self) -> &'static [u8] {
        match self {
            Refused::Limited => {
                b"too many new control codes from this network, try again in a few minutes"
            }
            Refused::Exhausted => b"the server has no free control codes left",
        }
    }
}

fn forget_waiter(all: &mut HashMap<u32, Vec<Waiter>>, code: u32, conn_id: u64) {
    if let Some(list) = all.get_mut(&code) {
        list.retain(|w| w.conn_id != conn_id);
        if list.is_empty() {
            all.remove(&code);
        }
    }
}

fn notify_device_status(
    controllers: &HashMap<String, Vec<ControllerConn>>,
    user_id: &str,
    device_id: String,
    code: u32,
    online: bool,
    name: String,
    os: String,
) {
    if let Some(list) = controllers.get(user_id) {
        for c in list {
            let _ = c.tx.send(ServerMsg::DeviceStatus {
                device_id: device_id.clone(),
                code,
                online,
                name: name.clone(),
                os: os.clone(),
            });
        }
    }
}

pub(super) struct HostConn<'a> {
    pub(super) conn: &'a quinn::Connection,
    pub(super) conn_id: u64,
    pub(super) peer: SocketAddr,
    pub(super) name: &'a str,
    pub(super) os: &'a str,
    pub(super) tx: &'a SignalTx,
}

impl Broker {
    pub(super) async fn host_loop(
        self: &Arc<Self>,
        host: &HostConn<'_>,
        mut host_account: Option<HostAccount>,
        mut recv: RecvStream,
        buf: &mut Vec<u8>,
        code: &mut Option<u32>,
    ) -> Result<()> {
        let peer = host.peer;
        let conn_id = host.conn_id;
        let mut auth_attempts: VecDeque<Instant> = VecDeque::new();
        while let Some(msg) = read_msg::<_, ClientMsg>(&mut recv, MAX_SIGNAL_MSG, buf).await? {
            match (msg, *code) {
                (
                    ClientMsg::Register {
                        reclaim,
                        keep,
                        rekey,
                        host_key,
                    },
                    None,
                ) => {
                    let host_key_hex = host_key.map(hex::encode);
                    let (got, barrier) = match self.register(
                        host,
                        reclaim,
                        keep,
                        rekey,
                        host_key_hex,
                        host_account.clone(),
                    ) {
                        Ok(r) => r,
                        Err(refused) => {
                            info!(%peer, conn_id, ?refused, "registration refused");
                            host.conn
                                .close(VarInt::from_u32(close::REGISTER_REFUSED), refused.reason());
                            return Ok(());
                        }
                    };
                    *code = Some(got);
                    if let Some(barrier) = barrier {
                        self.persisted(barrier).await;
                    }
                    if let Some((device_id, name, os, hk)) = self.announce(conn_id, got) {
                        let store = self.store.clone();
                        tokio::spawn(async move {
                            let _ = store
                                .record_device_registered(&device_id, got, name, os, hk)
                                .await;
                        });
                    }
                    let previous = reclaim.map(|r| r.code);
                    let how = match previous {
                        Some(p) if p == got => "took back its control code",
                        Some(_) => {
                            "its previous control code isn't available (changed, expired or not its own), got a new one"
                        }
                        None => "got a new control code",
                    };
                    info!(%peer, conn_id, code = got, ?previous, fixed = keep, rekey, "host registered: {how}");
                }
                (ClientMsg::Release, Some(c)) => {
                    if let Some(barrier) = self.release(conn_id, c) {
                        self.persisted(barrier).await;
                        info!(
                            %peer,
                            conn_id,
                            code = c,
                            "host changed its control code: the old one is retired (nobody can take it back, \
                             not handed out again for {} days)",
                            RETIRED_HOLD.as_secs() / (24 * 3600)
                        );
                    }
                }
                (ClientMsg::Rekey { secret }, Some(c)) => {
                    let Some((secret, barrier)) = self.rekey(conn_id, c, secret)? else {
                        continue;
                    };
                    if let Some(barrier) = barrier {
                        self.persisted(barrier).await;
                    }
                    let _ = host.tx.send(ServerMsg::Rekeyed { secret });
                    info!(%peer, conn_id, code = c, "host disconnected all its controllers: gave it a new secret, earlier reconnect tokens no longer work");
                }
                (ClientMsg::Authenticate { token }, cur_code) => {
                    let cleaned = token.as_deref().map(str::trim).filter(|s| !s.is_empty());
                    if cleaned.is_some() && !allow_quic_auth(&mut auth_attempts) {
                        warn!(%peer, conn_id, "host QUIC Authenticate rate limit exceeded");
                        let _ = host.tx.send(ServerMsg::AuthResult { account: None });
                        continue;
                    }
                    let (next_acct, info) = match cleaned {
                        Some(tok) => match self.store.verify_device_token(tok).await {
                            Ok(Some(v)) => {
                                let info = AccountInfo {
                                    user_id: v.user_id.clone(),
                                    username: v.username.clone(),
                                };
                                let acct = HostAccount {
                                    user_id: v.user_id,
                                    username: v.username,
                                    device_id: v.device_id,
                                    preferred_node_id: v.preferred_node_id,
                                };
                                (Some(acct), Some(info))
                            }
                            _ => {
                                tokio::time::sleep(Duration::from_millis(200)).await;
                                (None, None)
                            }
                        },
                        None => (None, None),
                    };
                    host_account = next_acct.clone();
                    if let Some(c) = cur_code {
                        self.update_host_auth(conn_id, c, next_acct);
                    }
                    let _ = host.tx.send(ServerMsg::AuthResult { account: info });
                }
                (ClientMsg::WakeReport { networks }, Some(c)) => {
                    if networks.len() > 8 || !networks.iter().all(WakeNetwork::valid) {
                        continue;
                    }
                    let account = {
                        let mut hosts = self.hosts.lock();
                        let Some(h) = hosts
                            .get_mut(&c)
                            .filter(|h| h.conn_id == conn_id && h.ready && !h.released)
                        else {
                            continue;
                        };
                        if h.wake
                            .reported
                            .is_some_and(|at| at.elapsed() < Duration::from_secs(10))
                        {
                            continue;
                        }
                        h.wake.networks = networks.clone();
                        h.wake.reported = Some(Instant::now());
                        h.account.clone()
                    };
                    if let Some(a) = account {
                        let targets = networks.into_iter().filter(|n| n.mac.is_some()).collect();
                        if let Err(e) = self
                            .store
                            .save_wake_networks(a.user_id, a.device_id, targets)
                            .await
                        {
                            warn!("could not persist wake capabilities: {e:?}");
                        }
                    }
                }
                (ClientMsg::WakeResult { request, sent }, Some(c)) => {
                    let mut hosts = self.hosts.lock();
                    if let Some(h) = hosts.get_mut(&c)
                        && h.conn_id == conn_id
                        && h.account.is_some()
                        && !h.released
                        && h.wake
                            .pending
                            .as_ref()
                            .is_some_and(|(id, _)| *id == request)
                        && let Some((_, tx)) = h.wake.pending.take()
                    {
                        let _ = tx.send(sent);
                    }
                }
                (ClientMsg::ReportLatency { latencies }, Some(c)) => {
                    self.update_host_latencies(conn_id, c, latencies);
                }
                (
                    ClientMsg::SessionDebugReport {
                        req_id,
                        session_id,
                        payload_json,
                    },
                    _,
                ) => {
                    self.resolve_debug_report(conn_id, session_id, req_id, payload_json);
                }
                (other, _) => warn!(%peer, "invalid message from host: {other:?}"),
            }
        }
        Ok(())
    }

    fn update_host_latencies(&self, conn_id: u64, code: u32, latencies: Vec<NodeLatency>) {
        let mut hosts = self.hosts.lock();
        if let Some(h) = hosts
            .get_mut(&code)
            .filter(|h| h.conn_id == conn_id && !h.released)
        {
            let now = Instant::now();
            h.latencies.clear();
            for item in latencies.into_iter().take(16) {
                h.latencies.insert(item.node_id.clone(), (item, now));
            }
        }
    }

    fn update_host_auth(&self, conn_id: u64, code: u32, next_acct: Option<HostAccount>) {
        let mut reg_sync = None;
        let mut offline_note = None;
        let mut online_note = None;

        {
            let mut hosts = self.hosts.lock();
            if let Some(h) = hosts
                .get_mut(&code)
                .filter(|h| h.conn_id == conn_id && !h.released)
            {
                h.wake = WakeRelay::default();
                let old = h.account.take();
                if let Some(old_acct) = old
                    && next_acct.as_ref().map(|a| &a.device_id) != Some(&old_acct.device_id)
                {
                    offline_note = Some((
                        old_acct.user_id,
                        old_acct.device_id,
                        h.name.clone(),
                        h.os.clone(),
                    ));
                }
                h.account = next_acct.clone();
                if h.ready
                    && let Some(acct) = next_acct
                {
                    online_note = Some((
                        acct.user_id,
                        acct.device_id.clone(),
                        h.name.clone(),
                        h.os.clone(),
                    ));
                    reg_sync = Some((
                        acct.device_id,
                        h.name.clone(),
                        h.os.clone(),
                        h.host_key.clone(),
                    ));
                }
            }
        }

        if offline_note.is_some() || online_note.is_some() {
            let controllers = self.controllers.lock();
            if let Some((uid, did, name, os)) = offline_note {
                notify_device_status(&controllers, &uid, did, code, false, name, os);
            }
            if let Some((uid, did, name, os)) = online_note {
                notify_device_status(&controllers, &uid, did, code, true, name, os);
            }
        }
        if let Some((did, name, os, hk)) = reg_sync {
            let store = self.store.clone();
            tokio::spawn(async move {
                let _ = store
                    .record_device_registered(&did, code, name, os, hk)
                    .await;
            });
        }
    }

    fn is_secret_revoked(&self, secret: &[u8; 16]) -> bool {
        self.revoked_secrets.lock().unwrap().contains(secret)
    }

    fn revoke_secret(&self, secret: [u8; 16]) {
        let mut set = self.revoked_secrets.lock().unwrap();
        if set.len() >= super::MAX_REVOKED_SECRETS {
            set.clear();
        }
        set.insert(secret);
    }

    #[allow(clippy::too_many_arguments)]
    fn register(
        &self,
        host: &HostConn<'_>,
        reclaim: Option<Reclaim>,
        keep: bool,
        rekey: bool,
        host_key: Option<String>,
        account: Option<HostAccount>,
    ) -> Result<(u32, Option<Barrier>), Refused> {
        let mut hosts = self.hosts.lock();
        let mut reserved = self.reserved.lock();
        let mut bindings = self.bindings.lock();
        let now = Instant::now();

        let mut chosen: Option<(u32, Secrets)> = None;
        if let Some(r) = reclaim.filter(|r| (CODE_MIN..=CODE_MAX).contains(&r.code)) {
            let owner = if let Some(old) = hosts.get(&r.code) {
                if old.released {
                    Owner::Other
                } else {
                    old.secrets.owner(&r.secret)
                }
            } else if let Some(res) = reserved.get(&r.code).filter(|res| res.until > now) {
                res.secrets.owner(&r.secret)
            } else {
                match bindings.check(r.code, &r.secret) {
                    Owner::Free
                        if self.issued_here(r.code, &r.secret)
                            && !self.is_secret_revoked(&r.secret) =>
                    {
                        Owner::Current
                    }
                    Owner::Free => Owner::Other,
                    owner => owner,
                }
            };
            let secrets = match owner {
                Owner::Current if !rekey => Some(Secrets::new(r.secret)),
                Owner::Current | Owner::Previous => Some(Secrets {
                    cur: self.issue_secret(r.code),
                    prev: Some(r.secret),
                }),
                Owner::Free | Owner::Other => None,
            };
            if let Some(secrets) = secrets {
                if let Some(old) = hosts.remove(&r.code) {
                    if let Some(prev) = old.secrets.prev
                        && prev != r.secret
                    {
                        self.revoke_secret(prev);
                    }
                    old.conn
                        .close(VarInt::from_u32(close::REPLACED), b"replaced");
                }
                if let Some(old_res) = reserved.remove(&r.code)
                    && let Some(prev) = old_res.secrets.prev
                    && prev != r.secret
                {
                    self.revoke_secret(prev);
                }
                chosen = Some((r.code, secrets));
            }
        }

        let (code, secrets) = match chosen {
            Some(chosen) => chosen,
            None => {
                let source = registration_key(host.peer.ip());
                if self.new_codes.count(source) >= self.cfg.new_codes_per_ip {
                    return Err(Refused::Limited);
                }
                let assignable = bindings.assignable();
                let free =
                    |c: &u32| !hosts.contains_key(c) && !reserved.contains_key(c) && assignable(*c);
                let mut rng = rand::rng();
                let code = (0..64)
                    .map(|_| rng.random_range(CODE_MIN..=CODE_MAX))
                    .find(free)
                    .or_else(|| {
                        let count = CODE_MAX - CODE_MIN + 1;
                        let start = rng.random_range(0..count);
                        (0..count)
                            .map(|i| CODE_MIN + (start + i) % count)
                            .find(free)
                    })
                    .ok_or(Refused::Exhausted)?;
                self.new_codes.hit(source);
                (code, Secrets::new(self.issue_secret(code)))
            }
        };
        let barrier = if keep {
            bindings
                .bind(code, &secrets.cur, secrets.prev.as_ref())
                .then(|| bindings.barrier())
        } else {
            bindings.remove(code);
            None
        };
        drop(bindings);

        hosts.insert(
            code,
            HostEntry {
                wake: WakeRelay::default(),
                conn_id: host.conn_id,
                ready: false,
                secrets,
                released: false,
                name: host.name.to_string(),
                os: host.os.to_string(),
                host_key,
                account,
                latencies: HashMap::new(),
                tx: host.tx.clone(),
                conn: host.conn.clone(),
                sessions: Arc::new(AtomicUsize::new(0)),
            },
        );
        Ok((code, barrier))
    }

    fn announce(
        &self,
        conn_id: u64,
        code: u32,
    ) -> Option<(String, String, String, Option<String>)> {
        let mut hosts = self.hosts.lock();
        let h = hosts.get_mut(&code).filter(|h| h.conn_id == conn_id)?;
        h.ready = true;
        let secret = h.secrets.cur;
        let _ = h.tx.send(ServerMsg::Registered { code, secret });

        if let Some(list) = self.waiters.lock().remove(&code) {
            for w in &list {
                debug!(
                    code,
                    ctrl = w.conn_id,
                    "telling a waiting controller that the host is back"
                );
                let _ = w.tx.send(ServerMsg::HostOnline { code });
            }
        }

        if let Some(acct) = &h.account {
            let controllers = self.controllers.lock();
            notify_device_status(
                &controllers,
                &acct.user_id,
                acct.device_id.clone(),
                code,
                true,
                h.name.clone(),
                h.os.clone(),
            );
            Some((
                acct.device_id.clone(),
                h.name.clone(),
                h.os.clone(),
                h.host_key.clone(),
            ))
        } else {
            None
        }
    }

    pub(super) fn expire_reserved(&self, now: Instant) {
        self.reserved.lock().retain(|_, r| r.until > now);
    }

    pub(super) fn expire_bindings(&self) {
        let hosts = self.hosts.lock();
        let mut bindings = self.bindings.lock();
        bindings.expire(|code| hosts.contains_key(&code));
    }

    pub(super) fn unregister(&self, conn_id: u64, code: u32) {
        let acct_info = {
            let mut hosts = self.hosts.lock();
            if !hosts.get(&code).is_some_and(|h| h.conn_id == conn_id) {
                return;
            }
            let h = hosts.remove(&code).unwrap();
            let acct_info = h.account.map(|a| (a, h.name, h.os));
            if !h.released {
                self.reserved.lock().insert(
                    code,
                    Reserved {
                        secrets: h.secrets,
                        until: Instant::now() + RESERVE_TTL,
                    },
                );
                self.bindings.lock().touch(code);
            }
            acct_info
        };

        if let Some((acct, name, os)) = acct_info {
            let controllers = self.controllers.lock();
            notify_device_status(
                &controllers,
                &acct.user_id,
                acct.device_id.clone(),
                code,
                false,
                name,
                os,
            );
            drop(controllers);
            if tokio::runtime::Handle::try_current().is_ok() {
                let store = self.store.clone();
                let did = acct.device_id;
                tokio::spawn(async move {
                    let _ = store.touch_device_seen(&did).await;
                });
            }
        }
    }

    fn release(&self, conn_id: u64, code: u32) -> Option<Barrier> {
        let mut hosts = self.hosts.lock();
        let h = hosts.get_mut(&code).filter(|h| h.conn_id == conn_id)?;
        h.released = true;
        self.revoke_secret(h.secrets.cur);
        if let Some(prev) = h.secrets.prev {
            self.revoke_secret(prev);
        }
        let mut bindings = self.bindings.lock();
        bindings.retire(code);
        Some(bindings.barrier())
    }

    fn rekey(
        &self,
        conn_id: u64,
        code: u32,
        known: [u8; 16],
    ) -> Result<Option<([u8; 16], Option<Barrier>)>> {
        let mut hosts = self.hosts.lock();
        let Some(h) = hosts
            .get_mut(&code)
            .filter(|h| h.conn_id == conn_id && !h.released)
        else {
            return Ok(None);
        };
        let owner = h.secrets.owner(&known);
        anyhow::ensure!(
            matches!(owner, Owner::Current | Owner::Previous),
            "rekey used an unknown host secret"
        );
        if owner == Owner::Current {
            if let Some(stale) = h.secrets.prev {
                self.revoke_secret(stale);
            }
            h.secrets = Secrets {
                cur: self.issue_secret(code),
                prev: Some(h.secrets.cur),
            };
        }
        let secrets = h.secrets;
        let mut bindings = self.bindings.lock();
        let barrier = bindings.contains(code).then(|| {
            if owner == Owner::Current {
                bindings.bind(code, &secrets.cur, secrets.prev.as_ref());
            }
            bindings.barrier()
        });
        Ok(Some((secrets.cur, barrier)))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn controller_loop(
        self: &Arc<Self>,
        conn_id: u64,
        peer: SocketAddr,
        name: String,
        initial_account: Option<CtrlAccount>,
        tx: SignalTx,
        mut recv: RecvStream,
        buf: &mut Vec<u8>,
    ) -> Result<()> {
        let account_state = Arc::new(Mutex::new(initial_account.clone()));
        if let Some(acct) = &initial_account {
            self.register_controller_conn(conn_id, acct, account_state.clone(), tx.clone());
        }

        let mut waiting: Vec<u32> = Vec::new();
        let mut ctrl_latencies: HashMap<String, (NodeLatency, Instant)> = HashMap::new();
        let mut auth_attempts: VecDeque<Instant> = VecDeque::new();
        let result = async {
            while let Some(msg) = read_msg::<_, ClientMsg>(&mut recv, MAX_SIGNAL_MSG, buf).await? {
                match msg {
                    ClientMsg::Connect {
                        req_id,
                        code,
                        resume,
                        init,
                        preferred_node,
                    } => {
                        if init.len() > MAX_MSG {
                            bail!("an oversized handshake message");
                        }
                        let cur_account = account_state.lock().unwrap().clone();
                        let now = Instant::now();
                        let fresh_latencies: HashMap<String, NodeLatency> = ctrl_latencies
                            .iter()
                            .filter(|(_, (_, ts))| now.saturating_duration_since(*ts) <= LATENCY_STALE)
                            .map(|(k, (lat, _))| (k.clone(), lat.clone()))
                            .collect();
                        let preferred_node = preferred_node
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let ctrl = Ctrl {
                            conn_id,
                            ip: limiter_key(peer.ip()),
                            peer,
                            name: &name,
                            account: cur_account.clone(),
                            tx: &tx,
                            latencies: fresh_latencies,
                            preferred_node,
                        };
                        let outcome = self.connect(&ctrl, code, resume, init.clone(), &mut waiting);
                        let result = match outcome {
                            Ok((grant, log_entry)) => {
                                let store = self.store.clone();
                                tokio::spawn(async move {
                                    let _ = store.log_connection_start(log_entry).await;
                                });
                                Ok(grant)
                            }
                            Err(Denied::Unknown)
                                if resume.is_none()
                                    && cur_account.is_some()
                                    && self
                                        .store
                                        .is_code_owned_by(
                                            &cur_account.as_ref().unwrap().user_id,
                                            code,
                                        )
                                        .await
                                        .unwrap_or(false) =>
                            {
                                match self.connect_or_wait_owned(
                                    &ctrl,
                                    code,
                                    init,
                                    &mut waiting,
                                ) {
                                    Ok((grant, log_entry)) => {
                                        let store = self.store.clone();
                                        tokio::spawn(async move {
                                            let _ = store.log_connection_start(log_entry).await;
                                        });
                                        Ok(grant)
                                    }
                                    Err(denied) => {
                                        info!(
                                            %peer,
                                            code,
                                            "connect request refused: {}",
                                            denied.describe()
                                        );
                                        Err(denied.error())
                                    }
                                }
                            }
                            Err(denied) => {
                                if denied == Denied::Unknown {
                                    self.record_failure(ctrl.ip);
                                    tokio::time::sleep(Duration::from_millis(400)).await;
                                }
                                info!(%peer, code, "connect request refused: {}", denied.describe());
                                Err(denied.error())
                            }
                        };
                        let _ = tx.send(ServerMsg::connect_result(req_id, result));
                    }
                    ClientMsg::ReportLatency { latencies } => {
                        let now = Instant::now();
                        ctrl_latencies.clear();
                        for item in latencies.into_iter().take(16) {
                            ctrl_latencies.insert(item.node_id.clone(), (item, now));
                        }
                    }
                    ClientMsg::Authenticate { token } => {
                        let cleaned = token.as_deref().map(str::trim).filter(|s| !s.is_empty());
                        if cleaned.is_some() && !allow_quic_auth(&mut auth_attempts) {
                            warn!(%peer, conn_id, "controller QUIC Authenticate rate limit exceeded");
                            let _ = tx.send(ServerMsg::AuthResult { account: None });
                            continue;
                        }
                        let (next_acct, info) = match cleaned {
                            Some(tok) => match self.store.verify_user_token(tok).await {
                                Ok(Some(v)) => {
                                    let info = AccountInfo {
                                        user_id: v.user_id.clone(),
                                        username: v.username.clone(),
                                    };
                                    let acct = CtrlAccount {
                                        user_id: v.user_id,
                                        username: v.username,
                                        session_id: v.session_id,
                                    };
                                    (Some(acct), Some(info))
                                }
                                _ => {
                                    tokio::time::sleep(Duration::from_millis(200)).await;
                                    (None, None)
                                }
                            },
                            None => (None, None),
                        };
                        self.unregister_controller_conn(conn_id);
                        *account_state.lock().unwrap() = next_acct.clone();
                        if let Some(acct) = &next_acct {
                            self.register_controller_conn(
                                conn_id,
                                acct,
                                account_state.clone(),
                                tx.clone(),
                            );
                        }
                        let _ = tx.send(ServerMsg::AuthResult { account: info });
                    }
                    ClientMsg::SessionDebugReport {
                        req_id,
                        session_id,
                        payload_json,
                    } => {
                        self.resolve_debug_report(conn_id, session_id, req_id, payload_json);
                    }
                    other => warn!(%peer, "invalid message from controller: {other:?}"),
                }
            }
            anyhow::Ok(())
        }
        .await;

        self.unregister_controller_conn(conn_id);
        let mut all = self.waiters.lock();
        for code in waiting {
            forget_waiter(&mut all, code, conn_id);
        }
        result
    }

    fn register_controller_conn(
        &self,
        conn_id: u64,
        acct: &CtrlAccount,
        state: Arc<Mutex<Option<CtrlAccount>>>,
        tx: SignalTx,
    ) {
        let mut map = self.controllers.lock();
        let list = map.entry(acct.user_id.clone()).or_default();
        list.retain(|c| c.conn_id != conn_id);
        list.push(ControllerConn {
            conn_id,
            session_id: acct.session_id.clone(),
            state,
            tx,
        });
    }

    fn unregister_controller_conn(&self, conn_id: u64) {
        let mut map = self.controllers.lock();
        map.retain(|_, list| {
            list.retain(|c| c.conn_id != conn_id);
            !list.is_empty()
        });
    }

    fn connect(
        &self,
        ctrl: &Ctrl<'_>,
        code: u32,
        resume: Option<ResumeToken>,
        init: Vec<u8>,
        waiting: &mut Vec<u32>,
    ) -> Result<(SessionGrant, NewConnectionLog), Denied> {
        let hosts = self.hosts.lock();
        let host = match resume {
            Some(token) => {
                if !self.vouches(code, &token) {
                    return Err(Denied::Revoked);
                }
                match hosts.get(&code) {
                    Some(h) if h.ready && !h.released => {
                        if !ct_eq(&self.resume_token(code, &h.secrets.cur), &token) {
                            return Err(Denied::Revoked);
                        }
                        h
                    }
                    Some(h) if h.released => {
                        return Err(Denied::Revoked);
                    }
                    None if self.bindings.lock().is_retired(code) => {
                        return Err(Denied::Revoked);
                    }
                    _ => {
                        self.wait(ctrl, code, waiting);
                        return Err(Denied::Offline);
                    }
                }
            }
            None => {
                if self.failure_count(ctrl.ip) >= FAIL_LIMIT {
                    return Err(Denied::Limited);
                }
                match hosts.get(&code) {
                    Some(h) if h.ready && !h.released => h,
                    _ => return Err(Denied::Unknown),
                }
            }
        };
        self.admit_session(ctrl, code, host, resume.is_some(), init, waiting)
    }

    fn connect_or_wait_owned(
        &self,
        ctrl: &Ctrl<'_>,
        code: u32,
        init: Vec<u8>,
        waiting: &mut Vec<u32>,
    ) -> Result<(SessionGrant, NewConnectionLog), Denied> {
        let hosts = self.hosts.lock();
        match hosts.get(&code) {
            Some(h) if h.ready && !h.released => {
                self.admit_session(ctrl, code, h, true, init, waiting)
            }
            _ => {
                self.wait(ctrl, code, waiting);
                Err(Denied::Offline)
            }
        }
    }

    fn admit_session(
        &self,
        ctrl: &Ctrl<'_>,
        code: u32,
        host: &HostEntry,
        wait_on_send_err: bool,
        init: Vec<u8>,
        waiting: &mut Vec<u32>,
    ) -> Result<(SessionGrant, NewConnectionLog), Denied> {
        let host_uid = host.account.as_ref().map(|a| a.user_id.as_str());
        let ctrl_uid = ctrl.account.as_ref().map(|a| a.user_id.as_str());
        let same_account = matches!((ctrl_uid, host_uid), (Some(a), Some(b)) if a == b);
        let both_guests = ctrl_uid.is_none() && host_uid.is_none();

        if both_guests && self.settings.guest_relay_kbps() == 0 {
            return Err(Denied::GuestDisabled);
        }

        let source = (ctrl.ip, code);
        if self.connects.count(source) >= self.cfg.connects_per_minute {
            return Err(Denied::Flooding);
        }
        let (slot, before) = SlotGuard::take(&host.sessions);
        if before >= self.cfg.max_sessions_per_host {
            return Err(Denied::Busy);
        }

        let (file_limit, throttle_kbps, session_limits, throttle, control_throttle) = if both_guests
        {
            (
                self.settings.guest_file_limit(),
                Some(self.settings.guest_relay_kbps()),
                Vec::new(),
                Some(Arc::new(SessionThrottle::new(
                    self.settings.guest_relay_kbps_atomic(),
                ))),
                Some(Arc::new(SessionThrottle::new_control(
                    self.settings.guest_relay_kbps_atomic(),
                ))),
            )
        } else {
            let decision = crate::subscriptions::resolve_session_quotas(
                host_uid,
                ctrl_uid,
                |uid| self.store.effective_quotas_sync(uid),
            );
            let (throttle, control_throttle) = match decision.throttle_kbps {
                Some(kbps) => {
                    let rate = Arc::new(AtomicU64::new(kbps));
                    (
                        Some(Arc::new(SessionThrottle::new(rate.clone()))),
                        Some(Arc::new(SessionThrottle::new_control(rate))),
                    )
                }
                None => (None, None),
            };
            (
                decision.file_limit,
                decision.throttle_kbps,
                decision.session_limits,
                throttle,
                control_throttle,
            )
        };

        let label = format!("{}@{} -> {code}", ctrl.name, ctrl.peer);
        let started_at_unix = now_secs();
        let ctrl_ip_str = ctrl.peer.ip().to_canonical().to_string();
        let host_device_id = host.account.as_ref().map(|a| a.device_id.clone());
        let host_user_id = host.account.as_ref().map(|a| a.user_id.clone());
        let ctrl_user_id = ctrl.account.as_ref().map(|a| a.user_id.clone());
        let ctrl_username = ctrl.account.as_ref().map(|a| a.username.clone());

        let cand_session_id = {
            let sessions = self.sessions.lock();
            for (uid, limit) in &session_limits {
                let active = sessions
                    .values()
                    .filter(|s| {
                        s.host_user_id.as_deref() == Some(uid.as_str())
                            || s.ctrl_user_id.as_deref() == Some(uid.as_str())
                    })
                    .count();
                if active >= *limit {
                    return Err(Denied::SessionLimitReached);
                }
            }
            let mut rng = rand::rng();
            loop {
                let candidate: u64 = rng.random();
                if candidate != 0 && !sessions.contains_key(&candidate) {
                    break candidate;
                }
            }
        };

        let now = Instant::now();
        let host_latencies: HashMap<String, NodeLatency> = host
            .latencies
            .iter()
            .filter(|(_, (_, ts))| now.saturating_duration_since(*ts) <= LATENCY_STALE)
            .map(|(k, (lat, _))| (k.clone(), lat.clone()))
            .collect();
        let eff_preferred = ctrl.preferred_node.as_deref().or_else(|| {
            host.account
                .as_ref()
                .and_then(|a| a.preferred_node_id.as_deref())
        });

        let costs = |reports: &HashMap<String, NodeLatency>| {
            reports.iter().map(|(id, report)| (id.clone(), report.route_cost_ms())).collect()
        };
        let sched = self
            .nodes
            .schedule_relays(
                self.mode,
                cand_session_id,
                &costs(&host_latencies),
                &costs(&ctrl.latencies),
                eff_preferred,
                throttle_kbps,
                file_limit,
                both_guests,
            )
            .map_err(|()| Denied::NoRelay)?;

        let host_peer = observed(&host.conn);
        let host_ip = host_peer.ip().to_canonical().to_string();
        let ctrl_peer = SocketAddr::new(ctrl.peer.ip().to_canonical(), ctrl.peer.port());
        let mut host_latencies_at_start: Vec<NodeLatency> = host_latencies
            .into_values()
            .collect();
        host_latencies_at_start.sort_by(|a, b| a.rtt_ms.cmp(&b.rtt_ms).then_with(|| a.node_id.cmp(&b.node_id)));
        let mut ctrl_latencies_at_start: Vec<NodeLatency> = ctrl
            .latencies
            .values().cloned()
            .collect();
        ctrl_latencies_at_start.sort_by(|a, b| a.rtt_ms.cmp(&b.rtt_ms).then_with(|| a.node_id.cmp(&b.node_id)));

        let session_id = self.insert_session(
            cand_session_id,
            Session {
                host: (host.conn_id, host.conn.clone()),
                ctrl: (ctrl.conn_id, ctrl.tx.conn.clone()),
                host_tx: host.tx.clone(),
                ctrl_tx: ctrl.tx.clone(),
                host_peer,
                ctrl_peer,
                host_code: code,
                host_device_id: host_device_id.clone(),
                host_user_id: host_user_id.clone(),
                host_name: host.name.clone(),
                host_os: host.os.clone(),
                host_ip,
                ctrl_user_id: ctrl_user_id.clone(),
                ctrl_username,
                ctrl_name: ctrl.name.to_string(),
                ctrl_ip: ctrl_ip_str.clone(),
                same_account,
                guest_throttled: both_guests,
                throttle_kbps,
                file_limit,
                throttle,
                control_throttle,
                routed_to_edge: sched.routed_to_edge,
                candidate_node_ids: sched.candidate_node_ids,
                relay_node_id: Mutex::new(sched.primary_node_id.clone()),
                relay_node_name: Mutex::new(sched.primary_node_name.clone()),
                center_activated: AtomicBool::new(false),
                edge_live: Mutex::new(None),
                host_latencies_at_start,
                ctrl_latencies_at_start,
                created: Instant::now(),
                started_at_unix,
                opened: [0; 2],
                frames: [0; 2],
                files: [0; 2],
                file_bytes: Arc::default(),
                relay_bytes: Arc::default(),
                prev_relay_bytes: AtomicU64::default(),
                current_bps: AtomicU64::default(),
                last_video_ms: Arc::new(AtomicU64::new(u64::MAX)),
                ended: tokio::sync::watch::Sender::new(false),
                _slot: slot,
                label: label.clone(),
            },
        );
        let incoming = ServerMsg::Incoming {
            session_id,
            peer: Peer {
                name: ctrl.name.to_string(),
                ip: ctrl.peer.ip(),
            },
            observed: observed(&host.conn),
            init,
            file_limit,
            same_account,
            relays: sched.host_relays,
        };
        if host.tx.send(incoming).is_err() {
            self.end_session(session_id);
            return Err(if wait_on_send_err {
                self.wait(ctrl, code, waiting);
                Denied::Offline
            } else {
                Denied::Unknown
            });
        }
        self.connects.hit(source);
        info!(
            session_id,
            same_account,
            guest_throttled = both_guests,
            routed_to_edge = sched.routed_to_edge,
            relay_node = %sched.primary_node_name,
            "{label}: session created"
        );

        let log_entry = NewConnectionLog {
            session_id: format!("{session_id:016x}"),
            host_code: code,
            host_device_id,
            host_user_id,
            host_name: host.name.clone(),
            controller_user_id: ctrl_user_id,
            controller_name: ctrl.name.to_string(),
            controller_ip: ctrl_ip_str,
            same_account,
            guest_throttled: both_guests,
            relay_node_id: sched.primary_node_id,
            relay_node_name: sched.primary_node_name,
            started_at: started_at_unix,
        };

        Ok((
            SessionGrant {
                session_id,
                host_name: host.name.clone(),
                host_os: host.os.clone(),
                resume: self.resume_token(code, &host.secrets.cur),
                observed: observed(&ctrl.tx.conn),
                file_limit,
                guest_throttled: both_guests,
                relays: sched.ctrl_relays,
            },
            log_entry,
        ))
    }

    fn wait(&self, ctrl: &Ctrl, code: u32, waiting: &mut Vec<u32>) {
        let mut all = self.waiters.lock();
        let list = all.entry(code).or_default();
        list.retain(|w| w.conn_id != ctrl.conn_id);
        list.push(Waiter {
            conn_id: ctrl.conn_id,
            tx: ctrl.tx.clone(),
        });
        waiting.retain(|c| *c != code);
        waiting.push(code);
        if waiting.len() > MAX_WAITING {
            let oldest = waiting.remove(0);
            forget_waiter(&mut all, oldest, ctrl.conn_id);
        }
    }

    // Both the list and the POST handler check the current, authenticated host registry.
    pub fn wake_relay(
        &self,
        user: &str,
        device: &str,
        targets: &[WakeNetwork],
        dispatch: bool,
    ) -> Result<Option<tokio::sync::oneshot::Receiver<bool>>, &'static str> {
        let mut hosts = self.hosts.lock();
        if targets.is_empty() {
            return Err("unsupported");
        }
        if hosts.values().any(|h| {
            h.ready && !h.released && h.account.as_ref().is_some_and(|a| a.device_id == device)
        }) {
            return Err("online");
        }
        let mut reason = "noRelay";
        for h in hosts.values_mut() {
            if !h.ready
                || h.released
                || !h
                    .account
                    .as_ref()
                    .is_some_and(|a| a.user_id == user && a.device_id != device)
            {
                continue;
            }
            let Some(target) = targets.iter().find(|n| h.wake.matches(n)) else {
                continue;
            };
            if !dispatch {
                return Ok(None);
            }
            if h.wake
                .last_request
                .is_some_and(|at| at.elapsed() < Duration::from_secs(10))
            {
                reason = "busy";
                continue;
            }
            let request = rand::random();
            let (tx, rx) = tokio::sync::oneshot::channel();
            if h.tx
                .send(ServerMsg::WakeLan {
                    request,
                    target: target.clone(),
                })
                .is_ok()
            {
                h.wake.last_request = Some(Instant::now());
                h.wake.pending = Some((request, tx));
                return Ok(Some(rx));
            }
        }
        Err(reason)
    }

    pub fn online_device_lives(&self) -> HashMap<String, OnlineDeviceLive> {
        let hosts = self.hosts.lock();
        let mut map = HashMap::new();
        for (&code, h) in hosts.iter() {
            if h.ready
                && !h.released
                && let Some(acct) = &h.account
            {
                map.insert(
                    acct.device_id.clone(),
                    OnlineDeviceLive {
                        code,
                        name: h.name.clone(),
                        os: h.os.clone(),
                        active_sessions: h.sessions.load(Ordering::Relaxed),
                    },
                );
            }
        }
        map
    }

    pub fn online_hosts_snapshot(&self) -> Vec<OnlineHostSnapshot> {
        let hosts = self.hosts.lock();
        let mut out: Vec<_> = hosts
            .iter()
            .filter(|(_, h)| h.ready && !h.released)
            .map(|(&code, h)| OnlineHostSnapshot {
                code,
                name: h.name.clone(),
                os: h.os.clone(),
                device_id: h.account.as_ref().map(|a| a.device_id.clone()),
                user_id: h.account.as_ref().map(|a| a.user_id.clone()),
                username: h.account.as_ref().map(|a| a.username.clone()),
                active_sessions: h.sessions.load(Ordering::Relaxed),
            })
            .collect();
        out.sort_by_key(|h| h.code);
        out
    }

    pub fn unbind_device(&self, device_id: &str) {
        let mut unbound = Vec::new();
        {
            let mut hosts = self.hosts.lock();
            for (&code, h) in hosts.iter_mut() {
                if let Some(acct) = &h.account
                    && acct.device_id == device_id
                {
                    let uid = acct.user_id.clone();
                    h.account = None;
                    let _ = h.tx.send(ServerMsg::DeviceUnbound {
                        device_id: device_id.to_string(),
                    });
                    unbound.push((uid, code, h.name.clone(), h.os.clone()));
                }
            }
        }
        if !unbound.is_empty() {
            let controllers = self.controllers.lock();
            for (uid, code, name, os) in &unbound {
                notify_device_status(
                    &controllers,
                    uid,
                    device_id.to_string(),
                    *code,
                    false,
                    name.clone(),
                    os.clone(),
                );
            }
        }
        for (_, code, _, _) in unbound {
            self.kick_same_account_sessions_for_host(code);
        }
    }

    pub fn unbind_user_devices(&self, user_id: &str) {
        let mut unbound = Vec::new();
        {
            let mut hosts = self.hosts.lock();
            for (&code, h) in hosts.iter_mut() {
                if let Some(acct) = &h.account
                    && acct.user_id == user_id
                {
                    let dev_id = acct.device_id.clone();
                    h.account = None;
                    let _ = h.tx.send(ServerMsg::DeviceUnbound {
                        device_id: dev_id.clone(),
                    });
                    unbound.push((dev_id, code, h.name.clone(), h.os.clone()));
                }
            }
        }
        if !unbound.is_empty() {
            let controllers = self.controllers.lock();
            for (dev_id, code, name, os) in &unbound {
                notify_device_status(
                    &controllers,
                    user_id,
                    dev_id.clone(),
                    *code,
                    false,
                    name.clone(),
                    os.clone(),
                );
            }
        }
        for (_, code, _, _) in unbound {
            self.kick_same_account_sessions_for_host(code);
        }
    }

    pub fn update_device_preferred_node(&self, device_id: &str, preferred_node_id: Option<String>) {
        let mut hosts = self.hosts.lock();
        for h in hosts.values_mut() {
            if let Some(acct) = &mut h.account
                && acct.device_id == device_id
            {
                acct.preferred_node_id = preferred_node_id.clone();
            }
        }
    }

    pub fn disconnect_user(&self, user_id: &str) {
        let mut controllers = self.controllers.lock();
        if let Some(list) = controllers.remove(user_id) {
            for c in list {
                *c.state.lock().unwrap() = None;
                let _ = c.tx.send(ServerMsg::AuthResult { account: None });
            }
        }
    }

    pub fn disconnect_user_session(&self, user_id: &str, session_id: &str) {
        let mut controllers = self.controllers.lock();
        if let Some(list) = controllers.get_mut(user_id) {
            list.retain(|c| {
                if c.session_id == session_id {
                    *c.state.lock().unwrap() = None;
                    let _ = c.tx.send(ServerMsg::AuthResult { account: None });
                    false
                } else {
                    true
                }
            });
            if list.is_empty() {
                controllers.remove(user_id);
            }
        }
    }

    pub fn disconnect_other_user_sessions(&self, user_id: &str, keep_session_id: &str) {
        let mut controllers = self.controllers.lock();
        if let Some(list) = controllers.get_mut(user_id) {
            list.retain(|c| {
                if c.session_id != keep_session_id {
                    *c.state.lock().unwrap() = None;
                    let _ = c.tx.send(ServerMsg::AuthResult { account: None });
                    false
                } else {
                    true
                }
            });
            if list.is_empty() {
                controllers.remove(user_id);
            }
        }
    }

    pub fn disconnect_host(&self, code: u32) -> bool {
        let target = self
            .hosts
            .lock()
            .get(&code)
            .map(|h| (h.conn_id, h.conn.clone()));
        let Some((conn_id, conn)) = target else {
            return false;
        };
        conn.close(
            VarInt::from_u32(close::REPLACED),
            b"disconnected by administrator",
        );
        self.kick_host_sessions(code);
        self.unregister(conn_id, code);
        true
    }

    pub(super) fn live_host_latencies(&self, code: u32, conn_id: u64) -> Option<Vec<NodeLatency>> {
        let hosts = self.hosts.lock();
        let h = hosts.get(&code)?;
        if h.conn_id != conn_id {
            return None;
        }
        let mut out: Vec<NodeLatency> = h
            .latencies
            .values()
            .map(|(lat, _)| lat.clone())
            .collect();
        out.sort_by(|a, b| a.rtt_ms.cmp(&b.rtt_ms).then_with(|| a.node_id.cmp(&b.node_id)));
        Some(out)
    }
}
