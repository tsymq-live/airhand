use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio::time::timeout;
use tracing::{debug, info, warn};

use crate::nodes::{AdminRelayNodeView, CenterToEdge, EdgeToCenter};
use crate::store::{CreateRelayNodeParams, RelayNodeRecord, UpdateRelayNodeParams};

use super::{AdminUser, ApiError, ClientCtx, HttpState, write_admin_audit};

fn merge_node(state: &HttpState, record: RelayNodeRecord) -> AdminRelayNodeView {
    state
        .broker
        .nodes()
        .merge_admin_views(vec![record])
        .0
        .pop()
        .unwrap()
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())?;
    let raw = raw.trim();
    let tok = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))?
        .trim();
    (!tok.is_empty()).then(|| tok.to_string())
}

pub async fn ws_connect(
    State(state): State<HttpState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let Some(token) = extract_bearer_token(&headers) else {
        return Err(ApiError::unauthorized(
            "unauthorized",
            "missing relay node bearer token",
        ));
    };
    let Some(node) = state.store.verify_relay_node_token(&token).await? else {
        return Err(ApiError::unauthorized(
            "unauthorized",
            "invalid or disabled relay node token",
        ));
    };
    Ok(ws.on_upgrade(move |socket| handle_node_ws(socket, state, node)))
}

async fn handle_node_ws(socket: WebSocket, state: HttpState, mut node: RelayNodeRecord) {
    let node_id = node.id.clone();
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<CenterToEdge>(64);
    let nodes = state.broker.nodes().clone();
    let (conn_seq, mut close_rx) = nodes.connect_node(node.clone(), cmd_tx);

    let hello = match timeout(Duration::from_secs(10), ws_rx.next()).await {
        Ok(Some(Ok(WsMessage::Text(txt)))) => serde_json::from_str::<EdgeToCenter>(&txt).ok(),
        _ => None,
    };
    let Some(EdgeToCenter::NodeHello {
        public_addr,
        cert_fp,
        version,
        region_hint,
    }) = hello
    else {
        warn!(%node_id, "edge node WSS connection did not send valid NodeHello");
        if nodes.disconnect_node(&node_id, conn_seq) {
            let _ = state.store.mark_relay_node_offline(&node_id).await;
        }
        let _ = ws_tx.close().await;
        return;
    };

    node = match state
        .store
        .mark_relay_node_hello(&node_id, &public_addr, &cert_fp, &version, &region_hint)
        .await
    {
        Ok(updated) => updated,
        Err(e) => {
            warn!(%node_id, err = ?e, "failed to record edge node hello; closing WSS connection");
            if nodes.disconnect_node(&node_id, conn_seq) {
                state.broker.handle_edge_node_offline(&node_id);
                let _ = state.store.mark_relay_node_offline(&node_id).await;
            }
            let _ = ws_tx.close().await;
            return;
        }
    };
    let node_name = node.name.clone();
    nodes.on_hello(&node_id, conn_seq, node.clone());
    info!(%node_id, %node_name, addr = %node.public_addr, "edge relay node WSS connected");

    let welcome = CenterToEdge::NodeWelcome {
        node_id: node_id.clone(),
        ticket_public_keys: state.store.ticket_signer().public_keys_hex(),
        draining: node.draining,
        heartbeat_interval_secs: 5,
    };
    let welcome_txt = serde_json::to_string(&welcome).unwrap();
    if ws_tx
        .send(WsMessage::Text(welcome_txt.into()))
        .await
        .is_err()
    {
        if nodes.disconnect_node(&node_id, conn_seq) {
            state.broker.handle_edge_node_offline(&node_id);
            let _ = state.store.mark_relay_node_offline(&node_id).await;
        }
        return;
    }

    let mut last_db_touch: Option<Instant> = None;
    let mut last_activity = Instant::now();
    let mut ping_tick = tokio::time::interval(Duration::from_secs(15));
    ping_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ping_tick.tick().await;
    let wait_close = async {
        while !*close_rx.borrow_and_update() {
            if close_rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    };
    tokio::pin!(wait_close);
    loop {
        tokio::select! {
            _ = &mut wait_close => {
                let _ = ws_tx.close().await;
                break;
            }
            _ = ping_tick.tick() => {
                if last_activity.elapsed() > Duration::from_secs(30) {
                    warn!(%node_id, "edge node WSS heartbeat/pong timed out");
                    let _ = ws_tx.close().await;
                    break;
                }
                if ws_tx.send(WsMessage::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else { break };
                let close_after = matches!(cmd, CenterToEdge::RevokeNode | CenterToEdge::Superseded);
                let txt = serde_json::to_string(&cmd).unwrap();
                if ws_tx.send(WsMessage::Text(txt.into())).await.is_err() {
                    break;
                }
                if close_after {
                    let _ = ws_tx.close().await;
                    break;
                }
            }
            msg = ws_rx.next() => {
                match msg {
                    Some(Ok(WsMessage::Text(txt))) => {
                        last_activity = Instant::now();
                        match serde_json::from_str::<EdgeToCenter>(&txt) {
                            Ok(EdgeToCenter::NodeHeartbeat {
                                active_sessions,
                                current_bps,
                                relay_total_bytes,
                                file_total_bytes,
                                sessions,
                            }) => {
                                nodes.on_heartbeat(
                                    &node_id,
                                    conn_seq,
                                    crate::nodes::EdgeHeartbeat {
                                        active_sessions,
                                        current_bps,
                                        relay_total_bytes,
                                        file_total_bytes,
                                        sessions: sessions.clone(),
                                    },
                                );
                                state.broker.sync_edge_heartbeat(&node_id, &node_name, &sessions);
                                if last_db_touch.is_none_or(|t| t.elapsed() >= Duration::from_secs(15)) {
                                    last_db_touch = Some(Instant::now());
                                    let store = state.store.clone();
                                    let nid = node_id.clone();
                                    tokio::spawn(async move {
                                        let _ = store.touch_relay_node_heartbeat(&nid).await;
                                    });
                                }
                            }
                            Ok(EdgeToCenter::SessionEnded {
                                session_id,
                                relay_bytes,
                                file_bytes,
                                end_reason,
                                ..
                            }) => {
                                if let Ok(sid) = u64::from_str_radix(session_id.trim(), 16) {
                                    state.broker.complete_edge_session(
                                        &node_id,
                                        &node_name,
                                        sid,
                                        relay_bytes,
                                        file_bytes,
                                        &end_reason,
                                    );
                                }
                            }
                            Ok(EdgeToCenter::SessionDebugReply {
                                req_id,
                                found,
                                debug,
                                error,
                            }) => {
                                nodes.resolve_session_debug(
                                    &node_id,
                                    req_id,
                                    found,
                                    debug.map(|b| *b),
                                    error,
                                );
                            }
                            Ok(EdgeToCenter::NodeHello { .. }) => {}
                            Err(e) => debug!(%node_id, "ignoring malformed edge WSS message: {e}"),
                        }
                    }
                    Some(Ok(WsMessage::Ping(p))) => {
                        last_activity = Instant::now();
                        if ws_tx.send(WsMessage::Pong(p)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Pong(_))) | Some(Ok(WsMessage::Binary(_))) => {
                        last_activity = Instant::now();
                    }
                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                }
            }
        }
    }

    if nodes.disconnect_node(&node_id, conn_seq) {
        info!(%node_id, %node_name, "edge relay node WSS disconnected");
        state.broker.handle_edge_node_offline(&node_id);
        let _ = state.store.mark_relay_node_offline(&node_id).await;
    }
}

fn control_plane_meta(state: &HttpState, ctx: &ClientCtx) -> (Option<String>, String) {
    let url = state.settings.snapshot().public_api_url.or_else(|| {
        ctx.host.as_deref().map(|h| {
            let scheme = if ctx.https { "https" } else { "http" };
            format!("{scheme}://{h}")
        })
    });
    (url, state.http_cert_fp.clone())
}

pub async fn list_nodes(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    ctx: ClientCtx,
) -> Result<Json<serde_json::Value>, ApiError> {
    let records = state.store.list_relay_nodes().await?;
    let (nodes, summary) = state.broker.nodes().merge_admin_views(records);
    let (control_url, control_cert_fp) = control_plane_meta(&state, &ctx);
    Ok(Json(serde_json::json!({
        "serverMode": state.broker.mode(),
        "controlUrl": control_url,
        "controlCertFp": control_cert_fp,
        "nodes": nodes,
        "summary": summary,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateNodeRequest {
    name: String,
    #[serde(default)]
    region: String,
    #[serde(default)]
    public_addr: String,
    weight: Option<i64>,
    max_bandwidth_mbps: Option<i64>,
    max_sessions: Option<i64>,
}

pub async fn create_node(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Json(req): Json<CreateNodeRequest>,
) -> Result<Response, ApiError> {
    let (token, record) = state
        .store
        .create_relay_node(CreateRelayNodeParams {
            name: req.name,
            region: req.region,
            public_addr: req.public_addr,
            weight: req.weight,
            max_bandwidth_mbps: req.max_bandwidth_mbps,
            max_sessions: req.max_sessions,
        })
        .await?;
    let node = merge_node(&state, record);
    let (control_url, control_cert_fp) = control_plane_meta(&state, &ctx);

    write_admin_audit(
        &state,
        &admin,
        &ctx,
        "admin_create_node",
        node.record.id.clone(),
        format!(
            "created relay node '{}' (region={})",
            node.record.name, node.record.region
        ),
    )
    .await;

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({
            "node": node,
            "nodeToken": token,
            "controlUrl": control_url,
            "controlCertFp": control_cert_fp,
        })),
    )
        .into_response())
}

pub async fn node_detail(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let rec = state
        .store
        .get_relay_node(&id)
        .await?
        .ok_or_else(|| ApiError::not_found("node_not_found", "relay node not found"))?;
    let node = merge_node(&state, rec);
    let active_sessions: Vec<_> = state
        .broker
        .active_sessions_snapshot()
        .into_iter()
        .filter(|s| s.relay_node_id.as_deref() == Some(id.as_str()))
        .collect();
    Ok(Json(serde_json::json!({
        "node": node,
        "activeSessions": active_sessions,
    })))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateNodeRequest {
    name: Option<String>,
    region: Option<String>,
    public_addr: Option<String>,
    weight: Option<i64>,
    max_bandwidth_mbps: Option<i64>,
    max_sessions: Option<i64>,
    draining: Option<bool>,
    disabled: Option<bool>,
}

pub async fn update_node(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
    Json(req): Json<UpdateNodeRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let updated = state
        .store
        .update_relay_node(
            &id,
            UpdateRelayNodeParams {
                name: req.name,
                region: req.region,
                public_addr: req.public_addr,
                weight: req.weight,
                max_bandwidth_mbps: req.max_bandwidth_mbps,
                max_sessions: req.max_sessions,
                draining: req.draining,
                disabled: req.disabled,
            },
        )
        .await?;
    state.broker.nodes().sync_record(updated.clone());
    if updated.disabled {
        state.broker.handle_edge_node_offline(&id);
    }
    let node = merge_node(&state, updated);

    write_admin_audit(
        &state,
        &admin,
        &ctx,
        "admin_update_node",
        id,
        format!(
            "updated node '{}' (weight={}, draining={}, disabled={})",
            node.record.name, node.record.weight, node.record.draining, node.record.disabled
        ),
    )
    .await;

    Ok(Json(serde_json::json!({ "node": node })))
}

#[derive(Deserialize)]
pub struct DrainNodeRequest {
    draining: bool,
}

pub async fn set_drain(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
    Json(req): Json<DrainNodeRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let updated = state
        .store
        .update_relay_node(
            &id,
            UpdateRelayNodeParams {
                draining: Some(req.draining),
                ..Default::default()
            },
        )
        .await?;
    state.broker.nodes().sync_record(updated.clone());
    let node = merge_node(&state, updated);

    write_admin_audit(
        &state,
        &admin,
        &ctx,
        "admin_drain_node",
        id,
        format!("node '{}' draining={}", node.record.name, req.draining),
    )
    .await;

    Ok(Json(serde_json::json!({ "node": node })))
}

pub async fn reset_token(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (token, updated) = state.store.reset_relay_node_token(&id).await?;
    state.broker.nodes().revoke_node(&id);
    state.broker.handle_edge_node_offline(&id);
    let _ = state.store.mark_relay_node_offline(&id).await;
    let node = merge_node(&state, updated);
    let (control_url, control_cert_fp) = control_plane_meta(&state, &ctx);

    write_admin_audit(
        &state,
        &admin,
        &ctx,
        "admin_reset_node_token",
        id,
        format!(
            "rotated token and revoked WSS connection for '{}'",
            node.record.name
        ),
    )
    .await;

    Ok(Json(serde_json::json!({
        "node": node,
        "nodeToken": token,
        "controlUrl": control_url,
        "controlCertFp": control_cert_fp,
    })))
}

pub async fn delete_node(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if state.broker.nodes().is_online(&id) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "node_online",
            "cannot delete an online node; stop or disable it first",
        ));
    }
    let deleted = state.store.delete_relay_node(&id).await?;
    if !deleted {
        return Err(ApiError::not_found(
            "node_not_found",
            "relay node not found",
        ));
    }

    write_admin_audit(
        &state,
        &admin,
        &ctx,
        "admin_delete_node",
        id,
        "deleted offline relay node",
    )
    .await;

    Ok(Json(serde_json::json!({ "ok": true })))
}
