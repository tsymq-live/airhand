use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use airhand_proto::SessionLane;
use airhand_proto::session::{DirectOffer, HostDatagram, HostMsg};
use anyhow::{Context, Result};
use quinn::{Connection, Endpoint, RecvStream};
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tracing::{debug, info, warn};

use super::select::{PROBE_EVERY, Selector, Switch};
use super::tls::{self, Cert};
use super::{Punch, Via, candidates, usable};
use crate::clock::now_us;
use crate::debug::{HostDirectState, canonical_addr};
use crate::host::{Acks, Outbox, Request};
use crate::lanes::{Feed, accept_direct, open_lane};
use crate::paths::{DatagramSender, Paths};
use crate::tasks::OwnedTask;

const MAX_ARRIVING: usize = 8;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const PUNCH_EVERY: Duration = Duration::from_millis(100);
const PUNCHES: usize = 30;
const RETRY_AFTER_LOSS: Duration = Duration::from_secs(2);
const RETRY_AFTER_FAILURE: [Duration; 2] = [Duration::from_secs(10), Duration::from_secs(30)];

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

struct Expecting(Arc<DirectHub>, [u8; 32]);

impl Drop for Expecting {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().expecting.remove(&self.1);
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
        let hub = Arc::new(Self {
            endpoint: endpoint.clone(),
            punch: punch.clone(),
            relay: relay.clone(),
            cert,
            state: Mutex::default(),
            expected: Notify::new(),
        });
        let task = OwnedTask(tokio::spawn(hub.clone().accept()));
        Ok((hub, task))
    }

    fn offering(self: &Arc<Self>) -> Offering {
        self.state.lock().unwrap().offering += 1;
        Offering(self.clone())
    }

    fn expect(self: &Arc<Self>, controller: [u8; 32]) -> (mpsc::Receiver<Connection>, Expecting) {
        let (tx, rx) = mpsc::channel(1);
        self.state.lock().unwrap().expecting.insert(controller, tx);
        self.expected.notify_waiters();
        (rx, Expecting(self.clone(), controller))
    }

    async fn accept(self: Arc<Self>) {
        let arriving = Arc::new(Semaphore::new(MAX_ARRIVING));
        while let Some(incoming) = self.endpoint.accept().await {
            let wanted = self.state.lock().unwrap().offering > 0;
            let permit = arriving.clone().try_acquire_owned();
            let (true, Ok(permit)) = (wanted, permit) else {
                incoming.refuse();
                continue;
            };
            let hub = self.clone();
            tokio::spawn(async move {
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
        let ours = candidates(&hub.endpoint, &hub.relay, s.link.observed, round).await;
        {
            let mut d = s.debug.lock().unwrap();
            d.state = "probing".into();
            d.round = round;
            d.failures = failures as u32;
            d.observed_addr = Some(canonical_addr(s.link.observed));
            d.local_candidates = ours.iter().copied().map(canonical_addr).collect();
            d.direct_peer_addr = None;
            d.media_path = "relay".into();
        }
        debug!(
            session_id = s.session_id,
            round,
            ?ours,
            "offering a direct path"
        );
        let offering = hub.offering();
        let offer = DirectOffer {
            round,
            addrs: ours,
            cert: hub.cert.fingerprint,
        };
        if s.out.send(&HostMsg::Direct(offer)).is_err() {
            return;
        }
        let conn = establish(&mut s, round).await;
        drop(offering);
        let used = match conn {
            Some((conn, first)) => {
                let peer_str = canonical_addr(conn.remote_address());
                info!(
                    session_id = s.session_id,
                    peer = %conn.remote_address(),
                    "direct path established"
                );
                {
                    let mut d = s.debug.lock().unwrap();
                    d.state = "established".into();
                    d.direct_peer_addr = Some(peer_str);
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
        let Some(wait) = RETRY_AFTER_FAILURE.get(failures) else {
            info!(
                session_id = s.session_id,
                "no direct path (symmetric NAT or a firewall?), staying on the relay"
            );
            let mut d = s.debug.lock().unwrap();
            d.state = "failed_relay_only".into();
            d.failures = failures as u32;
            d.direct_peer_addr = None;
            d.media_path = "relay".into();
            return;
        };
        failures += 1;
        {
            let mut d = s.debug.lock().unwrap();
            d.failures = failures as u32;
            d.state = "backoff".into();
        }
        debug!(
            session_id = s.session_id,
            round, "no direct path this round"
        );
        tokio::time::sleep(*wait).await;
    }
}

async fn establish(s: &mut Session, round: u32) -> Option<(Connection, RecvStream)> {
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
    let addrs = usable(&answer.addrs, &hub.endpoint);
    {
        let mut d = s.debug.lock().unwrap();
        d.peer_candidates = answer.addrs.iter().copied().map(canonical_addr).collect();
    }
    let (mut arrived, _expecting) = hub.expect(answer.cert);
    debug!(session_id = s.session_id, ?addrs, "punching");
    let punch = async {
        for _ in 0..PUNCHES {
            for a in &addrs {
                hub.punch.send(*a);
            }
            tokio::time::sleep(PUNCH_EVERY).await;
        }
        std::future::pending::<()>().await;
    };
    tokio::time::timeout(CONNECT_TIMEOUT, async {
        tokio::select! {
            () = punch => None,
            c = chosen(&mut arrived) => c,
        }
    })
    .await
    .ok()
    .flatten()
}

async fn chosen(arrived: &mut mpsc::Receiver<Connection>) -> Option<(Connection, RecvStream)> {
    let mut opened = JoinSet::new();
    loop {
        tokio::select! {
            Some(conn) = arrived.recv() => {
                opened.spawn(async move {
                    let first = conn.accept_uni().await;
                    (conn, first)
                });
            }
            Some(r) = opened.join_next() => {
                if let Ok((conn, Ok(first))) = r {
                    return Some((conn, first));
                }
            }
            else => return None,
        }
    }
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
    loop {
        let switch = tokio::select! {
            _ = tick.tick() => {
                let probe = HostDatagram::Probe { t: now_us() };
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
                let rtt = now_us().saturating_sub(t) as f64 / 1000.0;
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
