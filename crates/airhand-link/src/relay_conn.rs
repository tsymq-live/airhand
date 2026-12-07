use std::collections::{HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use airhand_proto::relay::{RelayAuth, RelayReady};
use airhand_proto::signal::RelayAssignment;
use airhand_proto::{CENTER_NODE_ID, MAX_SIGNAL_MSG};
use anyhow::{Context, Result, anyhow, bail};
use quinn::{ClientConfig, Connection, Endpoint, VarInt};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tracing::{info, warn};

use crate::bypass::{self, PhysicalUplink};
use crate::direct;
use crate::lanes::Router;
use crate::net;
use crate::tasks::OwnedTask;
use crate::wire::{read_msg, write_msg};

pub const RELAY_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
pub const PRIMARY_RELAY_BUDGET: Duration = Duration::from_millis(3500);
pub const FALLBACK_RELAY_BUDGET: Duration = Duration::from_secs(6);
const MAX_RELAYS: usize = 8;
const MAX_EDGE_ADDRS: usize = 8;
const EDGE_STAGGER: Duration = Duration::from_millis(250);

pub struct EdgeRelayGuard {
    conn: Connection,
    _router: OwnedTask<()>,
}

impl Drop for EdgeRelayGuard {
    fn drop(&mut self) {
        self.conn.close(VarInt::from_u32(0), b"session ended");
    }
}

struct CloseOnDrop(Option<Connection>);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        if let Some(conn) = self.0.take() {
            conn.close(VarInt::from_u32(0), b"relay auth aborted");
        }
    }
}

pub struct SelectedRelay {
    pub node_id: Option<String>,
    pub conn: Connection,
    pub router: Arc<Router>,
    pub guard: Option<EdgeRelayGuard>,
}

fn prepare_edge_addrs(addrs: Vec<SocketAddr>, allow_ipv6: bool) -> Vec<SocketAddr> {
    let mut seen = HashSet::new();
    let mut v4 = VecDeque::new();
    let mut v6 = VecDeque::new();
    for a in addrs {
        let a = SocketAddr::new(a.ip().to_canonical(), a.port());
        if a.port() == 0
            || !direct::usable_ip(a.ip())
            || (a.is_ipv6() && !allow_ipv6)
            || !seen.insert(a)
        {
            continue;
        }
        if a.is_ipv6() {
            v6.push_back(a);
        } else {
            v4.push_back(a);
        }
    }
    let mut out = Vec::with_capacity((v4.len() + v6.len()).min(MAX_EDGE_ADDRS));
    while out.len() < MAX_EDGE_ADDRS && (!v6.is_empty() || !v4.is_empty()) {
        if let Some(a) = v6.pop_front() {
            out.push(a);
            if out.len() >= MAX_EDGE_ADDRS {
                break;
            }
        }
        if let Some(a) = v4.pop_front() {
            out.push(a);
        }
    }
    out
}

async fn dial_edge(
    endpoint: Endpoint,
    cfg: ClientConfig,
    addr: SocketAddr,
    sni: String,
) -> Result<Connection> {
    let connecting = endpoint
        .connect_with(cfg, addr, &sni)
        .with_context(|| format!("can't start edge connection to {addr}"))?;
    match timeout(RELAY_CONNECT_TIMEOUT, connecting).await {
        Ok(Ok(conn)) => Ok(conn),
        Ok(Err(e)) => Err(anyhow::Error::new(e).context(format!("edge connect to {addr} failed"))),
        Err(_) => Err(anyhow!("timed out connecting to edge {addr}")),
    }
}

async fn connect_edge_candidate(
    endpoint: &Endpoint,
    cand: &RelayAssignment,
    session_id: u64,
    uplink: Option<&PhysicalUplink>,
) -> Result<(Connection, Arc<Router>, OwnedTask<()>)> {
    let expected_fp = net::parse_fingerprint(&cand.cert_fp)
        .context("invalid edge node certificate fingerprint")?
        .ok_or_else(|| anyhow!("missing edge node certificate fingerprint"))?;
    let sni = net::sni_for(&cand.addr);
    let mut addrs = if let Some(up) = uplink {
        let mut by = bypass::resolve_via_uplink(&cand.addr, up)
            .await
            .unwrap_or_default();
        if by.is_empty()
            && let Ok((sys, _)) = net::resolve_addr(&cand.addr).await
        {
            for a in sys {
                let c = SocketAddr::new(a.ip().to_canonical(), a.port());
                if !bypass::is_fake_or_tun_ip(c.ip()) && !by.contains(&c) {
                    by.push(c);
                }
            }
        }
        if by.is_empty() {
            bail!("edge node {} bypass DNS failed for {}", cand.node_id, cand.addr);
        }
        by
    } else {
        net::resolve_addr(&cand.addr).await?.0
    };
    if uplink.is_some() {
        addrs.retain(|a| !bypass::is_fake_or_tun_ip(a.ip()));
    }
    let local = endpoint
        .local_addr()
        .context("endpoint missing local address")?;
    let usable = prepare_edge_addrs(addrs, local.is_ipv6());
    if usable.is_empty() {
        bail!("edge node {} has no compatible address", cand.node_id);
    }

    let cfg = net::relay_client_config(expected_fp)?;
    let mut remaining = usable.into_iter();
    let mut tasks = JoinSet::new();
    let spawn_next = |tasks: &mut JoinSet<Result<Connection>>,
                      remaining: &mut std::vec::IntoIter<SocketAddr>|
     -> bool {
        if let Some(addr) = remaining.next() {
            tasks.spawn(dial_edge(endpoint.clone(), cfg.clone(), addr, sni.clone()));
            true
        } else {
            false
        }
    };
    spawn_next(&mut tasks, &mut remaining);

    let mut last_err = anyhow!("no edge address attempted");
    let mut connected: Option<Connection> = None;
    loop {
        let stagger = tokio::time::sleep(EDGE_STAGGER);
        tokio::pin!(stagger);
        let has_more = remaining.len() > 0;
        tokio::select! {
            Some(done) = tasks.join_next() => match done {
                Ok(Ok(conn)) => {
                    connected = Some(conn);
                    break;
                }
                Ok(Err(e)) => {
                    last_err = e;
                    if !spawn_next(&mut tasks, &mut remaining) && tasks.is_empty() {
                        break;
                    }
                }
                Err(e) => {
                    last_err = anyhow!("edge connection task failed: {e}");
                    if !spawn_next(&mut tasks, &mut remaining) && tasks.is_empty() {
                        break;
                    }
                }
            },
            _ = &mut stagger, if has_more => {
                spawn_next(&mut tasks, &mut remaining);
            }
            else => break,
        }
    }
    tasks.abort_all();
    while let Some(res) = tasks.join_next().await {
        if let Ok(Ok(extra)) = res {
            extra.close(VarInt::from_u32(0), b"superseded");
        }
    }
    let conn = connected.ok_or(last_err)?;

    let mut conn_guard = CloseOnDrop(Some(conn.clone()));
    let (router, router_task) = Router::start(&conn);
    let auth_res: Result<()> = async {
        let (mut send, mut recv) = conn.open_bi().await?;
        write_msg(
            &mut send,
            &RelayAuth {
                ticket: cand.ticket.clone(),
            },
        )
        .await?;
        let _ = send.finish();

        let mut buf = Vec::new();
        let ready: RelayReady = read_msg(&mut recv, MAX_SIGNAL_MSG, &mut buf)
            .await?
            .ok_or_else(|| anyhow!("edge relay closed auth stream before RelayReady"))?;
        if !ready.ok {
            bail!(
                "edge relay {} refused ticket: {}",
                cand.node_id,
                ready.reason.as_deref().unwrap_or("rejected")
            );
        }
        Ok(())
    }
    .await;

    if let Err(e) = auth_res {
        drop(router_task);
        drop(conn_guard);
        return Err(e);
    }
    conn_guard.0 = None;

    info!(session_id, node_id = %cand.node_id, addr = %conn.remote_address(), "edge relay session ready");
    Ok((conn, router, router_task))
}

pub async fn select_relay(
    endpoint: &Endpoint,
    center_conn: &Connection,
    center_router: &Arc<Router>,
    session_id: u64,
    relays: &[RelayAssignment],
) -> Result<SelectedRelay> {
    select_relay_with_uplink(endpoint, center_conn, center_router, session_id, relays, None).await
}

pub async fn select_relay_with_uplink(
    endpoint: &Endpoint,
    center_conn: &Connection,
    center_router: &Arc<Router>,
    session_id: u64,
    relays: &[RelayAssignment],
    uplink: Option<&PhysicalUplink>,
) -> Result<SelectedRelay> {
    if relays.is_empty() {
        return Ok(SelectedRelay {
            node_id: Some(CENTER_NODE_ID.to_string()),
            conn: center_conn.clone(),
            router: center_router.clone(),
            guard: None,
        });
    }

    let mut last_err: Option<anyhow::Error> = None;
    for (idx, cand) in relays.iter().take(MAX_RELAYS).enumerate() {
        if cand.node_id == CENTER_NODE_ID {
            info!(
                session_id,
                candidate = idx,
                "using center relay path for session"
            );
            return Ok(SelectedRelay {
                node_id: Some(CENTER_NODE_ID.to_string()),
                conn: center_conn.clone(),
                router: center_router.clone(),
                guard: None,
            });
        }
        let budget = if idx == 0 {
            PRIMARY_RELAY_BUDGET
        } else {
            FALLBACK_RELAY_BUDGET
        };
        match timeout(
            budget,
            connect_edge_candidate(endpoint, cand, session_id, uplink),
        )
        .await
        {
            Ok(Ok((conn, router, router_task))) => {
                return Ok(SelectedRelay {
                    node_id: Some(cand.node_id.clone()),
                    conn: conn.clone(),
                    router,
                    guard: Some(EdgeRelayGuard {
                        conn,
                        _router: router_task,
                    }),
                });
            }
            Ok(Err(e)) => {
                warn!(session_id, node_id = %cand.node_id, candidate = idx, "edge candidate failed: {e:#}");
                last_err = Some(e);
            }
            Err(_) => {
                warn!(session_id, node_id = %cand.node_id, candidate = idx, budget_ms = budget.as_millis() as u64, "edge candidate timed out");
                last_err = Some(anyhow!("edge relay {} timed out", cand.node_id));
            }
        }
    }

    Err(last_err.unwrap_or_else(|| anyhow!("no relay candidate succeeded")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn prepare_edge_addrs_filters_dedups_interleaves_and_caps() {
        let mut raw = vec![
            SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), 4433),
            SocketAddr::new(Ipv4Addr::new(198, 51, 100, 1).into(), 0),
            SocketAddr::new(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1).into(), 4433),
            SocketAddr::new(Ipv4Addr::new(198, 51, 100, 1).into(), 4433),
            SocketAddr::new(
                Ipv4Addr::new(198, 51, 100, 1).to_ipv6_mapped().into(),
                4433,
            ),
            SocketAddr::new(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1).into(), 4433),
        ];
        for i in 2..15u8 {
            raw.push(SocketAddr::new(Ipv4Addr::new(198, 51, 100, i).into(), 4433));
        }

        let selected = prepare_edge_addrs(raw.clone(), true);
        assert_eq!(selected.len(), MAX_EDGE_ADDRS);
        assert_eq!(
            selected[0],
            SocketAddr::new(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1).into(), 4433)
        );
        assert_eq!(
            selected[1],
            SocketAddr::new(Ipv4Addr::new(198, 51, 100, 1).into(), 4433)
        );
        assert_eq!(
            selected[2],
            SocketAddr::new(Ipv4Addr::new(198, 51, 100, 2).into(), 4433)
        );

        let v4_only = prepare_edge_addrs(raw, false);
        assert_eq!(v4_only.len(), MAX_EDGE_ADDRS);
        assert!(v4_only.iter().all(|a| a.is_ipv4()));
    }
}
