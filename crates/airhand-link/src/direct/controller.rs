use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_proto::SessionLane;
use airhand_proto::session::DirectOffer;
use anyhow::Result;
use quinn::{Connection, Endpoint};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tracing::{debug, info, warn};

use super::tls::{Cert, SERVER_NAME, client_config};
use super::{Paths, candidates, usable};
use crate::debug::{ControllerDirectState, canonical_addr};
use crate::lanes::{Feed, accept_direct, open_lane};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);

pub(crate) struct Session {
    pub endpoint: Endpoint,
    pub session_id: u64,
    pub observed: SocketAddr,
    pub paths: Paths,
    pub feed: Feed,
    pub offers: mpsc::Receiver<DirectOffer>,
    pub answer: Box<dyn Fn(DirectOffer) + Send + Sync>,
    pub debug: Arc<Mutex<ControllerDirectState>>,
}

pub(crate) async fn run(s: Session) {
    let Session {
        endpoint,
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
    loop {
        let offer = match next.take() {
            Some(o) => o,
            None => match offers.recv().await {
                Some(o) => o,
                None => return,
            },
        };
        let ours = candidates(&endpoint, paths.relay(), observed, offer.round).await;
        {
            let mut d = debug.lock().unwrap();
            d.observed_addr = Some(canonical_addr(observed));
            d.local_candidates = ours.iter().copied().map(canonical_addr).collect();
            d.peer_candidates = offer.addrs.iter().copied().map(canonical_addr).collect();
            d.direct_peer_addr = None;
        }
        debug!(session_id, round = offer.round, ?ours, theirs = ?offer.addrs, "the host offers a direct path");
        answer(DirectOffer {
            round: offer.round,
            addrs: ours,
            cert: cert.fingerprint,
        });
        let addrs = usable(&offer.addrs, &endpoint);
        let conn = tokio::select! {
            c = connect(&endpoint, &cert, offer.cert, &addrs) => c,
            o = offers.recv() => {
                next = o;
                if next.is_none() { return; }
                continue;
            }
        };
        let conn = match conn {
            Ok(c) => c,
            Err(e) => {
                debug!(session_id, "no direct path this round: {e:#}");
                continue;
            }
        };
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
            debug.lock().unwrap().direct_peer_addr = Some(peer_addr);
        }
        info!(session_id, peer = %conn.remote_address(), "direct path established");
        let mut tasks = JoinSet::new();
        tasks.spawn(accept_direct(conn.clone(), session_id, feed.clone(), None));
        tasks.spawn(paths.attach(conn.clone(), send));
        tokio::select! {
            e = conn.closed() => info!(session_id, "direct path closed: {e}"),
            o = offers.recv() => next = o,
        }
        paths.detach();
        debug.lock().unwrap().direct_peer_addr = None;
        drop(tasks);
        conn.close(0u32.into(), b"closed");
        if next.is_none() && offers.is_closed() {
            return;
        }
    }
}

async fn connect(
    endpoint: &Endpoint,
    cert: &Cert,
    host: [u8; 32],
    addrs: &[SocketAddr],
) -> Result<Connection> {
    let config = client_config(cert, host)?;
    tokio::time::timeout(CONNECT_TIMEOUT, async {
        let mut attempts = JoinSet::new();
        for &addr in addrs {
            attempts.spawn(endpoint.connect_with(config.clone(), addr, SERVER_NAME)?);
        }
        let mut last = anyhow::anyhow!("the host has no usable address");
        while let Some(done) = attempts.join_next().await {
            match done {
                Ok(Ok(conn)) => return Ok(conn),
                Ok(Err(e)) => last = e.into(),
                Err(e) => last = e.into(),
            }
        }
        Err(last)
    })
    .await
    .map_err(|_| anyhow::anyhow!("timed out connecting the direct path"))?
}
