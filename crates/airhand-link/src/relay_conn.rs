//! 按中心下发的候选边缘中继序列建连并执行确定性超时回落。
//!
//! 两端共享中心下发的同一份有序候选列表：
//! * 第 0 顺位边缘节点拥有 `3.5s`（`PRIMARY_RELAY_BUDGET`）总汇合预算（含 `3s` QUIC 建连 + `RelayAuth`/`RelayReady`）；
//! * 若第 0 顺位任一端建连失败、超时或 3.5s 内未收到 `RelayReady { ok: true }`，两端均确定性地推进到下一候选（次优边缘或 `CENTER_NODE_ID`）。

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use airhand_proto::relay::{RelayAuth, RelayReady};
use airhand_proto::signal::RelayAssignment;
use airhand_proto::{CENTER_NODE_ID, MAX_SIGNAL_MSG};
use anyhow::{Context, Result, anyhow, bail};
use quinn::{Connection, Endpoint, VarInt};
use tokio::time::timeout;
use tracing::{info, warn};

use crate::lanes::Router;
use crate::net;
use crate::tasks::OwnedTask;
use crate::wire::{read_msg, write_msg};

/// 单个边缘候选节点 QUIC 握手超时。
pub const RELAY_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// 第 0 顺位边缘节点从发起到收到 `RelayReady` 的总预算（3.5s）。
pub const PRIMARY_RELAY_BUDGET: Duration = Duration::from_millis(3500);
/// 备用边缘节点总预算（6s）。
pub const FALLBACK_RELAY_BUDGET: Duration = Duration::from_secs(6);

/// 持有专属边缘 QUIC 连接及对应 [`Router`] 任务；会话结束时自动关闭连接。
pub struct EdgeRelayGuard {
    conn: Connection,
    _router: OwnedTask<()>,
}

impl Drop for EdgeRelayGuard {
    fn drop(&mut self) {
        self.conn.close(VarInt::from_u32(0), b"session ended");
    }
}

/// [`select_relay`] 的选路结果：可能落在某个边缘 QUIC 连接，或回落至既有的中心连接。
pub struct SelectedRelay {
    pub conn: Connection,
    pub router: Arc<Router>,
    pub guard: Option<EdgeRelayGuard>,
}

async fn connect_edge_candidate(
    endpoint: &Endpoint,
    cand: &RelayAssignment,
    session_id: u64,
) -> Result<(Connection, Arc<Router>, OwnedTask<()>)> {
    let expected_fp = net::parse_fingerprint(&cand.cert_fp)
        .context("invalid edge node certificate fingerprint")?
        .ok_or_else(|| anyhow!("missing edge node certificate fingerprint"))?;
    let (addrs, sni) = net::resolve_addr(&cand.addr).await?;
    let local = endpoint
        .local_addr()
        .context("endpoint missing local address")?;
    let usable: Vec<SocketAddr> = addrs
        .into_iter()
        .map(|a| SocketAddr::new(a.ip().to_canonical(), a.port()))
        .filter(|a| (a.is_ipv4() || local.is_ipv6()) && a.port() != 0)
        .collect();
    if usable.is_empty() {
        bail!("edge node {} has no compatible address", cand.node_id);
    }

    let cfg = net::relay_client_config(expected_fp)?;
    let mut last_err = anyhow!("no edge address attempted");
    let mut connected: Option<Connection> = None;
    for addr in usable {
        let connecting = endpoint.connect_with(cfg.clone(), addr, &sni)?;
        match timeout(RELAY_CONNECT_TIMEOUT, connecting).await {
            Ok(Ok(conn)) => {
                connected = Some(conn);
                break;
            }
            Ok(Err(e)) => last_err = e.into(),
            Err(_) => last_err = anyhow!("timed out connecting to edge {addr}"),
        }
    }
    let conn = connected.ok_or(last_err)?;

    // 在发 RelayAuth 之前先启动 Router：一旦对端稍早收到 RelayReady 并立刻开出流，
    // Router 会把早到的控制流暂存到 early 队列里，防止竞争丢流。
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
        conn.close(VarInt::from_u32(0), b"relay auth failed");
        drop(router_task);
        return Err(e);
    }

    info!(session_id, node_id = %cand.node_id, addr = %conn.remote_address(), "edge relay session ready");
    Ok((conn, router, router_task))
}

/// 按中心下发的有序 `relays` 依次尝试边缘节点或中心兜底通道。
pub async fn select_relay(
    endpoint: &Endpoint,
    center_conn: &Connection,
    center_router: &Arc<Router>,
    session_id: u64,
    relays: &[RelayAssignment],
) -> Result<SelectedRelay> {
    if relays.is_empty() {
        return Ok(SelectedRelay {
            conn: center_conn.clone(),
            router: center_router.clone(),
            guard: None,
        });
    }

    let mut last_err: Option<anyhow::Error> = None;
    for (idx, cand) in relays.iter().enumerate() {
        if cand.node_id == CENTER_NODE_ID {
            info!(
                session_id,
                candidate = idx,
                "using center relay path for session"
            );
            return Ok(SelectedRelay {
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
        match timeout(budget, connect_edge_candidate(endpoint, cand, session_id)).await {
            Ok(Ok((conn, router, router_task))) => {
                return Ok(SelectedRelay {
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
