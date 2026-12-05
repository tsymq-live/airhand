//! 管理后台 HTTP 接口：系统概览、用户与邀请码管理、设备解绑、会话强制踢下线、热配置及审计/连接日志。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header::{self, ACCEPT_LANGUAGE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::auth::validate_email;
use crate::mailer::{self, EmailPurpose};
use crate::settings::{SettingsUpdate, SmtpConfigUpdate, merge_smtp};
use crate::store::{
    AuditLogFilter, BatchUsersAction, ConnectionLogFilter, EmailLogFilter, OwnedDeviceRecord,
    UserFilter,
};

use super::{AdminUser, ApiError, ClientCtx, HttpState};

fn normalize_os_label(raw: &str) -> &'static str {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.contains("mac") || lower.contains("darwin") {
        "macOS"
    } else if lower.contains("win") {
        "Windows"
    } else if lower.contains("android") {
        "Android"
    } else if lower.contains("linux") {
        "Linux"
    } else if lower.contains("ios") || lower.contains("iphone") || lower.contains("ipad") {
        "iOS"
    } else {
        "Other"
    }
}

pub async fn overview(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let stats = state.broker.stats();
    let online_hosts = state.broker.online_hosts_snapshot();
    let active_sessions = state.broker.active_sessions_snapshot();
    let (bandwidth_current_bps, bandwidth_history) = state.broker.cluster_bandwidth_snapshot();
    let (_, edge_relay_total, edge_file_total, _) = state.broker.nodes().aggregate_runtime_stats();
    let node_records = state.store.list_relay_nodes().await?;
    let (merged_nodes, nodes_summary) = state.broker.nodes().merge_admin_views(node_records);
    let user_count = state.store.user_count().await?;
    let bound_devices = state.store.list_all_bound_devices().await?;
    let settings = state.settings.snapshot().masked();

    let direct_sessions = active_sessions
        .iter()
        .filter(|s| s.path_mode == "direct")
        .count();
    let relay_sessions = active_sessions.len().saturating_sub(direct_sessions);
    let same_account_sessions = active_sessions.iter().filter(|s| s.same_account).count();
    let guest_throttled_sessions = active_sessions
        .iter()
        .filter(|s| s.guest_throttled)
        .count();
    let authenticated_sessions = active_sessions
        .iter()
        .filter(|s| s.controller_user_id.is_some() || s.same_account)
        .count();
    let guest_sessions = active_sessions.len().saturating_sub(authenticated_sessions);

    let mut os_counts: std::collections::HashMap<&'static str, (u64, u64)> =
        std::collections::HashMap::new();
    for host in &online_hosts {
        let entry = os_counts
            .entry(normalize_os_label(&host.os))
            .or_insert((0, 0));
        entry.0 += 1;
    }
    for dev in &bound_devices {
        let entry = os_counts
            .entry(normalize_os_label(&dev.os))
            .or_insert((0, 0));
        entry.1 += 1;
    }
    let mut os_distribution: Vec<(&'static str, u64, serde_json::Value)> = os_counts
        .into_iter()
        .map(|(os, (online, bound))| {
            (
                os,
                online + bound,
                serde_json::json!({
                    "os": os,
                    "online": online,
                    "bound": bound,
                }),
            )
        })
        .collect();
    os_distribution.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let os_distribution: Vec<serde_json::Value> =
        os_distribution.into_iter().map(|(_, _, val)| val).collect();

    let mut node_loads: Vec<serde_json::Value> = Vec::new();
    if state.broker.mode() != crate::nodes::ServerMode::Control {
        let center_sessions = active_sessions
            .iter()
            .filter(|s| {
                s.relay_node_id.is_none()
                    || s.relay_node_id.as_deref() == Some(airhand_proto::CENTER_NODE_ID)
            })
            .count();
        node_loads.push(serde_json::json!({
            "id": airhand_proto::CENTER_NODE_ID,
            "name": "center",
            "region": "",
            "status": "online",
            "connected": true,
            "draining": false,
            "activeSessions": center_sessions,
            "maxSessions": 0,
            "currentBps": bandwidth_current_bps.saturating_sub(nodes_summary.total_bps),
            "maxBandwidthMbps": 0,
            "relayTotalBytes": state.broker.relay_total_bytes(),
            "fileTotalBytes": state.broker.relayed_file_bytes(),
        }));
    }
    for n in merged_nodes {
        node_loads.push(serde_json::json!({
            "id": n.record.id,
            "name": n.record.name,
            "region": n.record.region,
            "status": n.record.status,
            "connected": n.connected,
            "draining": n.record.draining,
            "activeSessions": n.active_sessions,
            "maxSessions": n.record.max_sessions,
            "currentBps": n.current_bps,
            "maxBandwidthMbps": n.record.max_bandwidth_mbps,
            "relayTotalBytes": n.relay_total_bytes,
            "fileTotalBytes": n.file_total_bytes,
        }));
    }

    let connection_stats = state
        .store
        .overview_connection_stats(crate::store::now_secs())
        .await?;
    let recent_connections = state.store.list_connection_logs(6, 0).await?;
    let storage_stats = state.store.storage_stats().await?;

    Ok(Json(serde_json::json!({
        "uptimeSecs": state.broker.uptime_secs(),
        "serverMode": state.broker.mode(),
        "certFingerprint": state.broker.cert_fingerprint(),
        "stats": {
            "hosts": stats.hosts,
            "sessions": stats.sessions,
            "starting": stats.starting,
            "fixed": stats.fixed,
            "retired": stats.retired,
        },
        "nodesSummary": nodes_summary,
        "userCount": user_count,
        "boundDeviceCount": bound_devices.len(),
        "onlineHostCount": online_hosts.len(),
        "activeSessionCount": active_sessions.len(),
        "relayTotalBytes": state.broker.relay_total_bytes().saturating_add(edge_relay_total),
        "relayedFileBytes": state.broker.relayed_file_bytes().saturating_add(edge_file_total),
        "bandwidthCurrentBps": bandwidth_current_bps,
        "bandwidthHistory": bandwidth_history,
        "connectionStats": connection_stats,
        "sessionBreakdown": {
            "direct": direct_sessions,
            "relay": relay_sessions,
            "sameAccount": same_account_sessions,
            "guestThrottled": guest_throttled_sessions,
            "authenticated": authenticated_sessions,
            "guest": guest_sessions,
        },
        "osDistribution": os_distribution,
        "nodeLoads": node_loads,
        "recentConnections": recent_connections,
        "storageStats": storage_stats,
        "settings": settings,
    })))
}

#[derive(Deserialize, Default)]
pub struct ListUsersQuery {
    q: Option<String>,
    role: Option<String>,
    status: Option<String>,
    limit: Option<String>,
    offset: Option<String>,
}

pub async fn list_users(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<ListUsersQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let filter = UserFilter {
        query: clean_opt(query.q),
        role: clean_opt(query.role).filter(|r| r != "all"),
        status: clean_opt(query.status).filter(|s| s != "all"),
        limit: parse_opt_usize(query.limit.as_deref(), "limit")?,
        offset: parse_opt_usize(query.offset.as_deref(), "offset")?.unwrap_or(0),
    };
    let (users, total) = state.store.list_users_filtered(filter).await?;
    Ok(Json(serde_json::json!({ "users": users, "total": total })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminCreateUserRequest {
    username: String,
    password: String,
    display_name: Option<String>,
    email: Option<String>,
    role: Option<String>,
    email_verified: Option<bool>,
}

pub async fn create_user(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Json(req): Json<AdminCreateUserRequest>,
) -> Result<Response, ApiError> {
    let user = state
        .store
        .admin_create_user_with_verified(
            req.username,
            req.password,
            req.display_name,
            req.email,
            req.role,
            req.email_verified,
        )
        .await?;

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_create_user".into(),
            user.id.clone(),
            ctx.ip.to_string(),
            format!("created user '{}' (role={})", user.username, user.role),
        )
        .await;

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "user": user })),
    )
        .into_response())
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AdminUpdateUserRequest {
    role: Option<String>,
    disabled: Option<bool>,
    display_name: Option<String>,
    email: Option<String>,
    password: Option<String>,
    email_verified: Option<bool>,
}

pub async fn update_user(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
    Json(req): Json<AdminUpdateUserRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let password_reset = req.password.as_ref().is_some_and(|p| !p.is_empty());
    let (user, disabled_now) = state
        .store
        .admin_update_user(
            id.clone(),
            req.role,
            req.disabled,
            req.display_name,
            req.email,
            req.password,
            req.email_verified,
        )
        .await?;

    if disabled_now {
        state.broker.disconnect_user(&id);
        state.broker.kick_user_sessions(&id);
    }

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_update_user".into(),
            user.id.clone(),
            ctx.ip.to_string(),
            format!(
                "updated '{}' (role={}, disabled={}, passwordReset={})",
                user.username, user.role, user.disabled, password_reset
            ),
        )
        .await;

    Ok(Json(serde_json::json!({ "user": user })))
}

pub async fn delete_user(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let deleted_devices = state.store.admin_delete_user(&id).await?;
    state.broker.disconnect_user(&id);
    state.broker.kick_user_sessions(&id);
    for did in &deleted_devices {
        state.broker.unbind_device(did);
    }

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_delete_user".into(),
            id,
            ctx.ip.to_string(),
            format!("deleted user and {} bound devices", deleted_devices.len()),
        )
        .await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "deletedDevices": deleted_devices,
    })))
}

pub async fn user_detail(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let detail = state.store.get_user_detail(&id, &admin.session_id).await?;
    let live = state.broker.online_device_lives();
    let bound_devices: Vec<AdminBoundDeviceView> = detail
        .bound_devices
        .into_iter()
        .map(|device| {
            let entry = live.get(&device.id);
            AdminBoundDeviceView {
                online: entry.is_some(),
                active_sessions: entry.map_or(0, |l| l.active_sessions),
                device,
            }
        })
        .collect();
    Ok(Json(serde_json::json!({
        "user": detail.user,
        "boundDevices": bound_devices,
        "sessions": detail.sessions,
        "oauthIdentities": detail.oauth_identities,
        "recentConnections": detail.recent_connections,
        "recentAudits": detail.recent_audits,
    })))
}

pub async fn revoke_user_sessions(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !state.store.user_exists(&id).await? {
        return Err(ApiError::not_found("user_not_found", "user not found"));
    }
    let revoked = state.store.revoke_all_user_sessions(&id).await?;
    state.broker.disconnect_user(&id);
    let kicked_active = state.broker.kick_user_sessions(&id);

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_revoke_user_sessions".into(),
            id,
            ctx.ip.to_string(),
            format!("revoked {revoked} login sessions, kicked {kicked_active} active sessions"),
        )
        .await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "revoked": revoked,
        "kickedActive": kicked_active,
    })))
}

pub async fn revoke_single_user_session(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path((id, session_id)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ok = state.store.revoke_session(&id, &session_id).await?;
    if !ok {
        return Err(ApiError::not_found(
            "session_not_found",
            "user session not found",
        ));
    }
    state.broker.disconnect_user_session(&id, &session_id);

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_revoke_user_session".into(),
            format!("{id}:{session_id}"),
            ctx.ip.to_string(),
            "revoked single user session".into(),
        )
        .await;

    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct BatchUsersRequest {
    ids: Vec<String>,
    action: String,
}

pub async fn batch_users(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Json(req): Json<BatchUsersRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let action = match req.action.trim() {
        "disable" => BatchUsersAction::Disable,
        "enable" => BatchUsersAction::Enable,
        "revoke_sessions" => BatchUsersAction::RevokeSessions,
        _ => {
            return Err(ApiError::bad_request(
                "invalid_action",
                "action must be disable, enable, or revoke_sessions",
            ));
        }
    };
    if req.ids.is_empty() {
        return Err(ApiError::bad_request("empty_ids", "ids must not be empty"));
    }

    let result = state
        .store
        .admin_batch_users(&admin.user_id, req.ids, action)
        .await?;

    if matches!(
        action,
        BatchUsersAction::Disable | BatchUsersAction::RevokeSessions
    ) {
        for uid in &result.affected_ids {
            state.broker.disconnect_user(uid);
            state.broker.kick_user_sessions(uid);
        }
    }

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_batch_users".into(),
            req.action.clone(),
            ctx.ip.to_string(),
            format!(
                "action={}, affected={}, skipped={}",
                req.action, result.affected, result.skipped
            ),
        )
        .await;

    Ok(Json(serde_json::json!(result)))
}

pub async fn list_invites(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let invites = state.store.list_invites().await?;
    Ok(Json(serde_json::json!({ "invites": invites })))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CreateInviteRequest {
    max_uses: Option<i64>,
    expires_in_secs: Option<i64>,
    note: Option<String>,
}

pub async fn create_invite(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    body: Option<Json<CreateInviteRequest>>,
) -> Result<Response, ApiError> {
    let req = body.map(|Json(b)| b).unwrap_or_default();
    let max_uses = req.max_uses.unwrap_or(1);
    let invite = state
        .store
        .create_invite(
            &admin.user_id,
            max_uses,
            req.expires_in_secs,
            req.note.unwrap_or_default(),
        )
        .await?;

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_create_invite".into(),
            invite.code.clone(),
            ctx.ip.to_string(),
            format!("maxUses={}, note={}", invite.max_uses, invite.note),
        )
        .await;

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "invite": invite })),
    )
        .into_response())
}

pub async fn delete_invite(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(code): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let deleted = state.store.delete_invite(&code).await?;
    if !deleted {
        return Err(ApiError::not_found(
            "invite_not_found",
            "invite code not found",
        ));
    }

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_delete_invite".into(),
            code,
            ctx.ip.to_string(),
            "deleted invite code".into(),
        )
        .await;

    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AdminBoundDeviceView {
    #[serde(flatten)]
    device: OwnedDeviceRecord,
    online: bool,
    active_sessions: usize,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ListDevicesQuery {
    tab: Option<String>,
    q: Option<String>,
    status: Option<String>,
    os: Option<String>,
    owner_type: Option<String>,
    limit: Option<String>,
    offset: Option<String>,
}

pub async fn list_devices(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<ListDevicesQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let tab = clean_opt(query.tab);
    let q_lc = clean_opt(query.q).map(|s| s.to_ascii_lowercase());
    let status = clean_opt(query.status);
    let os_lc = clean_opt(query.os)
        .filter(|s| s != "all")
        .map(|s| s.to_ascii_lowercase());
    let owner_type = clean_opt(query.owner_type);
    let limit = parse_opt_usize(query.limit.as_deref(), "limit")?.map(|n| n.clamp(1, 200));
    let offset = parse_opt_usize(query.offset.as_deref(), "offset")?.unwrap_or(0);

    let bound = state.store.list_all_bound_devices().await?;
    let live = state.broker.online_device_lives();
    let online_hosts = state.broker.online_hosts_snapshot();

    let mut bound_views: Vec<AdminBoundDeviceView> = bound
        .into_iter()
        .map(|device| {
            let entry = live.get(&device.id);
            AdminBoundDeviceView {
                online: entry.is_some(),
                active_sessions: entry.map_or(0, |l| l.active_sessions),
                device,
            }
        })
        .filter(|item| {
            if let Some(q) = &q_lc {
                let code_str = format!("{:06}", item.device.code);
                let hits = code_str.contains(q)
                    || item.device.hostname.to_ascii_lowercase().contains(q)
                    || item.device.alias.to_ascii_lowercase().contains(q)
                    || item.device.owner_username.to_ascii_lowercase().contains(q)
                    || item.device.id.to_ascii_lowercase().contains(q)
                    || item.device.user_id.to_ascii_lowercase().contains(q);
                if !hits {
                    return false;
                }
            }
            if let Some(st) = status.as_deref() {
                match st {
                    "online" if !item.online => return false,
                    "offline" if item.online => return false,
                    _ => {}
                }
            }
            if let Some(os) = &os_lc
                && !item.device.os.to_ascii_lowercase().contains(os)
            {
                return false;
            }
            true
        })
        .collect();

    let bound_total = bound_views.len();
    if let Some(lim) = limit
        && tab.as_deref() != Some("online")
    {
        bound_views = paginate_vec(bound_views, offset, lim);
    }

    let mut filtered_online: Vec<crate::broker::OnlineHostSnapshot> = online_hosts
        .into_iter()
        .filter(|h| {
            if let Some(q) = &q_lc {
                let code_str = format!("{:06}", h.code);
                let hits = code_str.contains(q)
                    || h.name.to_ascii_lowercase().contains(q)
                    || h.username
                        .as_deref()
                        .is_some_and(|u| u.to_ascii_lowercase().contains(q))
                    || h.device_id
                        .as_deref()
                        .is_some_and(|d| d.to_ascii_lowercase().contains(q));
                if !hits {
                    return false;
                }
            }
            if let Some(os) = &os_lc
                && !h.os.to_ascii_lowercase().contains(os)
            {
                return false;
            }
            if let Some(ot) = owner_type.as_deref() {
                match ot {
                    "bound" if h.device_id.is_none() => return false,
                    "guest" if h.device_id.is_some() => return false,
                    _ => {}
                }
            }
            if let Some(st) = status.as_deref() {
                match st {
                    "offline" => return false,
                    "busy" | "in_session" if h.active_sessions == 0 => return false,
                    "idle" if h.active_sessions > 0 => return false,
                    _ => {}
                }
            }
            true
        })
        .collect();

    let online_total = filtered_online.len();
    if let Some(lim) = limit
        && tab.as_deref() == Some("online")
    {
        filtered_online = paginate_vec(filtered_online, offset, lim);
    }

    Ok(Json(serde_json::json!({
        "boundDevices": bound_views,
        "boundTotal": bound_total,
        "onlineHosts": filtered_online,
        "onlineTotal": online_total,
    })))
}

#[derive(Deserialize)]
pub struct BatchUnbindRequest {
    ids: Vec<String>,
}

pub async fn batch_unbind_devices(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Json(req): Json<BatchUnbindRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let unique_ids = dedupe_strings(req.ids);
    if unique_ids.is_empty() {
        return Err(ApiError::bad_request("empty_ids", "ids must not be empty"));
    }

    let mut unbound_ids = Vec::new();
    let mut skipped = 0usize;
    for id in unique_ids {
        match state.store.unbind_device(None, &id).await {
            Ok((_uid, _code)) => {
                state.broker.unbind_device(&id);
                unbound_ids.push(id);
            }
            Err(crate::store::StoreError::NotFound(_, _)) => {
                skipped += 1;
            }
            Err(e) => return Err(e.into()),
        }
    }

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_batch_unbind_devices".into(),
            unbound_ids.join(","),
            ctx.ip.to_string(),
            format!("unbound={}, skipped={skipped}", unbound_ids.len()),
        )
        .await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "unbound": unbound_ids.len(),
        "skipped": skipped,
    })))
}

pub async fn unbind_device(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (owner_uid, code) = state.store.unbind_device(None, &id).await?;
    state.broker.unbind_device(&id);

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_unbind_device".into(),
            id,
            ctx.ip.to_string(),
            format!("unbound device (ownerUserId={owner_uid}, code={code})"),
        )
        .await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "ownerUserId": owner_uid,
        "code": code,
    })))
}

pub async fn host_detail(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Path(code_raw): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let code = parse_host_code(&code_raw)?;
    let online_host = state
        .broker
        .online_hosts_snapshot()
        .into_iter()
        .find(|h| h.code == code);
    let bound_device = state.store.get_owned_device_by_code(code).await?;
    let recent_connections = state.store.list_host_connection_logs(code, 20).await?;

    if online_host.is_none() && bound_device.is_none() && recent_connections.is_empty() {
        return Err(ApiError::not_found("host_not_found", "host code not found"));
    }

    let active_sessions: Vec<_> = state
        .broker
        .active_sessions_snapshot()
        .into_iter()
        .filter(|s| s.host_code == code)
        .collect();

    Ok(Json(serde_json::json!({
        "onlineHost": online_host,
        "boundDevice": bound_device,
        "activeSessions": active_sessions,
        "recentConnections": recent_connections,
    })))
}

pub async fn kick_host_sessions(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(code_raw): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let code = parse_host_code(&code_raw)?;
    let online = state
        .broker
        .online_hosts_snapshot()
        .into_iter()
        .any(|h| h.code == code);
    let kicked = state.broker.kick_host_sessions(code);
    if !online && kicked == 0 {
        return Err(ApiError::not_found(
            "host_not_found",
            "online host not found",
        ));
    }

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_kick_host_sessions".into(),
            format!("{code:06}"),
            ctx.ip.to_string(),
            format!("kicked {kicked} active sessions for host {code:06}"),
        )
        .await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "kicked": kicked,
    })))
}

pub async fn disconnect_host(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(code_raw): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let code = parse_host_code(&code_raw)?;
    if !state.broker.disconnect_host(code) {
        return Err(ApiError::not_found(
            "host_not_found",
            "online host not found",
        ));
    }

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_disconnect_host".into(),
            format!("{code:06}"),
            ctx.ip.to_string(),
            format!("forced host {code:06} offline and closed active sessions"),
        )
        .await;

    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionsQuery {
    q: Option<String>,
    path_mode: Option<String>,
    throttled: Option<String>,
    node_id: Option<String>,
    sort: Option<String>,
}

pub async fn list_sessions(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<ListSessionsQuery>,
) -> Json<serde_json::Value> {
    let q_lc = clean_opt(query.q).map(|s| s.to_ascii_lowercase());
    let path_mode = clean_opt(query.path_mode).filter(|s| s != "all");
    let throttled = clean_opt(query.throttled).filter(|s| s != "all");
    let node_id = clean_opt(query.node_id).filter(|s| s != "all");
    let sort = clean_opt(query.sort);

    let mut sessions: Vec<_> = state
        .broker
        .active_sessions_snapshot()
        .into_iter()
        .filter(|s| {
            if let Some(q) = &q_lc {
                let code_str = format!("{:06}", s.host_code);
                let hits = s.session_id.to_ascii_lowercase().contains(q)
                    || code_str.contains(q)
                    || s.host_name.to_ascii_lowercase().contains(q)
                    || s.controller_name.to_ascii_lowercase().contains(q)
                    || s.controller_ip.to_ascii_lowercase().contains(q)
                    || s.relay_node_name.to_ascii_lowercase().contains(q)
                    || s.controller_username
                        .as_deref()
                        .is_some_and(|u| u.to_ascii_lowercase().contains(q));
                if !hits {
                    return false;
                }
            }
            if let Some(pm) = path_mode.as_deref()
                && s.path_mode != pm
            {
                return false;
            }
            if let Some(nid) = node_id.as_deref() {
                if nid == airhand_proto::CENTER_NODE_ID {
                    if s.relay_node_id.is_some()
                        && s.relay_node_id.as_deref() != Some(airhand_proto::CENTER_NODE_ID)
                    {
                        return false;
                    }
                } else if s.relay_node_id.as_deref() != Some(nid) {
                    return false;
                }
            }
            if let Some(th) = throttled.as_deref() {
                match th {
                    "yes" if !s.guest_throttled => return false,
                    "no" if s.guest_throttled => return false,
                    _ => {}
                }
            }
            true
        })
        .collect();

    match sort.as_deref() {
        Some("bps_desc") => sessions.sort_by(|a, b| {
            b.current_bps
                .cmp(&a.current_bps)
                .then_with(|| (b.relay_bytes + b.file_bytes).cmp(&(a.relay_bytes + a.file_bytes)))
                .then_with(|| b.started_at.cmp(&a.started_at))
        }),
        Some("bytes_desc") => sessions.sort_by(|a, b| {
            (b.relay_bytes + b.file_bytes)
                .cmp(&(a.relay_bytes + a.file_bytes))
                .then_with(|| b.started_at.cmp(&a.started_at))
        }),
        Some("duration_desc") => sessions.sort_by(|a, b| {
            b.duration_secs
                .cmp(&a.duration_secs)
                .then_with(|| b.started_at.cmp(&a.started_at))
        }),
        Some("started_desc") => sessions.sort_by(|a, b| b.started_at.cmp(&a.started_at)),
        _ => {}
    }

    Json(serde_json::json!({ "sessions": sessions }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchKickSessionsRequest {
    session_ids: Vec<String>,
}

pub async fn batch_kick_sessions(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Json(req): Json<BatchKickSessionsRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let unique = dedupe_strings(req.session_ids);
    if unique.is_empty() {
        return Err(ApiError::bad_request(
            "empty_session_ids",
            "sessionIds must not be empty",
        ));
    }

    let mut parsed = Vec::with_capacity(unique.len());
    for raw in &unique {
        parsed.push(parse_session_id(raw)?);
    }

    let mut kicked = 0usize;
    let mut skipped = 0usize;
    for sid in parsed {
        if state.broker.force_kick_session(sid) {
            kicked += 1;
        } else {
            skipped += 1;
        }
    }

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_batch_kick_sessions".into(),
            unique.join(","),
            ctx.ip.to_string(),
            format!("kicked={kicked}, skipped={skipped}"),
        )
        .await;

    Ok(Json(serde_json::json!({
        "ok": true,
        "kicked": kicked,
        "skipped": skipped,
    })))
}

pub async fn kick_session(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let sid = parse_session_id(&id)?;

    if !state.broker.force_kick_session(sid) {
        return Err(ApiError::not_found(
            "session_not_found",
            "active session not found",
        ));
    }

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_kick_session".into(),
            format!("{sid:016x}"),
            ctx.ip.to_string(),
            "kicked active relay/signaling session".into(),
        )
        .await;

    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn get_settings(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "settings": state.settings.snapshot().masked(),
    }))
}

pub async fn update_settings(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Json(upd): Json<SettingsUpdate>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut next = state.settings.snapshot();
    next.apply_update(upd)
        .map_err(|msg| ApiError::bad_request("invalid_settings", msg))?;

    let audit_detail = format!(
        "registrationMode={}, guestRelayKbps={}, fileLimit={:?}, guestFileLimit={:?}, auditRetentionDays={}, connectionRetentionDays={}, emailRetentionDays={}, emailVerifyRegister={}, emailVerifyLogin={}, smtpEnabled={}, oauth=[google:{}, github:{}, wechat:{}]",
        next.registration_mode.as_str(),
        next.guest_relay_kbps,
        next.file_limit_bytes,
        next.guest_file_limit_bytes,
        next.audit_log_retention_days,
        next.connection_log_retention_days,
        next.email_log_retention_days,
        next.email_verify_register,
        next.email_verify_login,
        next.smtp.enabled,
        next.oauth_google.enabled,
        next.oauth_github.enabled,
        next.oauth_wechat.enabled,
    );

    state.store.save_settings(next).await?;

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_update_settings".into(),
            "settings".into(),
            ctx.ip.to_string(),
            audit_detail,
        )
        .await;

    Ok(Json(serde_json::json!({
        "settings": state.settings.snapshot().masked(),
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestSmtpRequest {
    to_email: String,
    smtp: Option<SmtpConfigUpdate>,
    lang: Option<String>,
}

pub async fn test_smtp(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    headers: HeaderMap,
    Json(req): Json<TestSmtpRequest>,
) -> Result<Response, ApiError> {
    let to_email = req.to_email.trim().to_string();
    validate_email(&to_email).map_err(|m| ApiError::bad_request("invalid_email", m))?;

    let cur_smtp = state.settings.snapshot().smtp;
    let cfg = match req.smtp {
        Some(mut upd) => {
            upd.enabled = true;
            merge_smtp(&cur_smtp, upd)
                .map_err(|msg| ApiError::bad_request("invalid_settings", msg))?
        }
        None => {
            if !cur_smtp.is_configured() {
                return Err(ApiError::bad_request(
                    "smtp_not_configured",
                    "outgoing email (SMTP) is not configured",
                ));
            }
            cur_smtp
        }
    };

    let lang = req
        .lang
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            headers
                .get(ACCEPT_LANGUAGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.split(',').next())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });

    let (subject, text_body, html_body) = mailer::build_test_email(&cfg, lang.as_deref());
    let result = mailer::send_and_log(
        &state.store,
        &cfg,
        EmailPurpose::Test,
        &to_email,
        &subject,
        &text_body,
        &html_body,
        Some(admin.user_id.clone()),
        admin.username.clone(),
        ctx.ip.to_string(),
    )
    .await;

    match result {
        Ok(log) => {
            let _ = state
                .store
                .write_audit(
                    Some(admin.user_id),
                    admin.username,
                    "admin_test_smtp".into(),
                    to_email,
                    ctx.ip.to_string(),
                    "sent".into(),
                )
                .await;
            Ok(Json(serde_json::json!({ "ok": true, "log": log })).into_response())
        }
        Err((log, err)) => {
            let err_msg = format!("{err:#}");
            let _ = state
                .store
                .write_audit(
                    Some(admin.user_id),
                    admin.username,
                    "admin_test_smtp".into(),
                    to_email,
                    ctx.ip.to_string(),
                    format!("failed: {err_msg}"),
                )
                .await;
            Ok((
                StatusCode::BAD_GATEWAY,
                Json(serde_json::json!({
                    "ok": false,
                    "error": "smtp_test_failed",
                    "message": err_msg,
                    "log": log,
                })),
            )
                .into_response())
        }
    }
}

const EXPORT_MAX_ROWS: usize = 50_000;

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogsQuery {
    q: Option<String>,
    actor: Option<String>,
    action: Option<String>,
    ip: Option<String>,
    from_ts: Option<String>,
    to_ts: Option<String>,
    limit: Option<String>,
    offset: Option<String>,
    format: Option<String>,
}

impl AuditLogsQuery {
    fn into_filter(
        self,
        default_limit: usize,
        max_limit: usize,
    ) -> Result<AuditLogFilter, ApiError> {
        let limit = parse_opt_usize(self.limit.as_deref(), "limit")?
            .unwrap_or(default_limit)
            .clamp(1, max_limit);
        let offset = parse_opt_usize(self.offset.as_deref(), "offset")?.unwrap_or(0);
        Ok(AuditLogFilter {
            query: clean_opt(self.q),
            actor: clean_opt(self.actor),
            action: clean_opt(self.action).filter(|a| a != "all"),
            ip: clean_opt(self.ip),
            from_ts: parse_opt_i64(self.from_ts.as_deref(), "fromTs")?,
            to_ts: parse_opt_i64(self.to_ts.as_deref(), "toTs")?,
            limit,
            offset,
        })
    }
}

pub async fn list_audit_logs(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Query(q): Query<AuditLogsQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let filter = q.into_filter(50, 200)?;
    let (logs, total) = state.store.list_audit_logs_filtered(filter).await?;
    Ok(Json(serde_json::json!({ "logs": logs, "total": total })))
}

pub async fn export_audit_logs(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Query(mut q): Query<AuditLogsQuery>,
) -> Result<Response, ApiError> {
    let fmt = clean_opt(q.format.take())
        .unwrap_or_else(|| "csv".to_string())
        .to_ascii_lowercase();
    if fmt != "csv" && fmt != "json" {
        return Err(ApiError::bad_request(
            "invalid_format",
            "format must be csv or json",
        ));
    }
    q.limit = Some(EXPORT_MAX_ROWS.to_string());
    q.offset = Some("0".to_string());
    let filter = q.into_filter(EXPORT_MAX_ROWS, EXPORT_MAX_ROWS)?;
    let (logs, total) = state.store.list_audit_logs_filtered(filter).await?;

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_export_audit_logs".into(),
            fmt.clone(),
            ctx.ip.to_string(),
            format!("exported {} of {total} audit logs ({fmt})", logs.len()),
        )
        .await;

    let ts = crate::store::now_secs();
    if fmt == "json" {
        let payload = serde_json::to_vec_pretty(&serde_json::json!({
            "exportedAt": ts,
            "total": total,
            "truncated": total > logs.len(),
            "logs": logs,
        }))
        .map_err(|e| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                e.to_string(),
            )
        })?;
        return Ok(download_response(
            "application/json; charset=utf-8",
            &format!("airhand-plus-audit-logs-{ts}.json"),
            payload,
        ));
    }

    let mut csv =
        String::from("\u{FEFF}id,createdAt,actorUserId,actorUsername,action,target,ip,detail\r\n");
    for row in &logs {
        csv.push_str(&format!(
            "{},{},{},{},{},{},{},{}\r\n",
            csv_cell(&row.id.to_string()),
            csv_cell(&row.created_at.to_string()),
            csv_cell(row.actor_user_id.as_deref().unwrap_or("")),
            csv_cell(&row.actor_username),
            csv_cell(&row.action),
            csv_cell(&row.target),
            csv_cell(&row.ip),
            csv_cell(&row.detail),
        ));
    }
    Ok(download_response(
        "text/csv; charset=utf-8",
        &format!("airhand-plus-audit-logs-{ts}.csv"),
        csv.into_bytes(),
    ))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionLogsQuery {
    q: Option<String>,
    user: Option<String>,
    host_code: Option<String>,
    ip: Option<String>,
    node_id: Option<String>,
    end_reason: Option<String>,
    from_ts: Option<String>,
    to_ts: Option<String>,
    limit: Option<String>,
    offset: Option<String>,
    format: Option<String>,
}

impl ConnectionLogsQuery {
    fn into_filter(
        self,
        default_limit: usize,
        max_limit: usize,
    ) -> Result<ConnectionLogFilter, ApiError> {
        let limit = parse_opt_usize(self.limit.as_deref(), "limit")?
            .unwrap_or(default_limit)
            .clamp(1, max_limit);
        let offset = parse_opt_usize(self.offset.as_deref(), "offset")?.unwrap_or(0);
        Ok(ConnectionLogFilter {
            query: clean_opt(self.q),
            user: clean_opt(self.user),
            host_code: parse_opt_u32(self.host_code.as_deref(), "hostCode")?,
            ip: clean_opt(self.ip),
            node_id: clean_opt(self.node_id).filter(|n| n != "all"),
            end_reason: clean_opt(self.end_reason).filter(|r| r != "all"),
            from_ts: parse_opt_i64(self.from_ts.as_deref(), "fromTs")?,
            to_ts: parse_opt_i64(self.to_ts.as_deref(), "toTs")?,
            limit,
            offset,
        })
    }
}

pub async fn list_connection_logs(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Query(q): Query<ConnectionLogsQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let filter = q.into_filter(50, 200)?;
    let (logs, total) = state.store.list_connection_logs_filtered(filter).await?;
    Ok(Json(serde_json::json!({ "logs": logs, "total": total })))
}

pub async fn export_connection_logs(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Query(mut q): Query<ConnectionLogsQuery>,
) -> Result<Response, ApiError> {
    let fmt = clean_opt(q.format.take())
        .unwrap_or_else(|| "csv".to_string())
        .to_ascii_lowercase();
    if fmt != "csv" && fmt != "json" {
        return Err(ApiError::bad_request(
            "invalid_format",
            "format must be csv or json",
        ));
    }
    q.limit = Some(EXPORT_MAX_ROWS.to_string());
    q.offset = Some("0".to_string());
    let filter = q.into_filter(EXPORT_MAX_ROWS, EXPORT_MAX_ROWS)?;
    let (logs, total) = state.store.list_connection_logs_filtered(filter).await?;

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_export_connection_logs".into(),
            fmt.clone(),
            ctx.ip.to_string(),
            format!("exported {} of {total} connection logs ({fmt})", logs.len()),
        )
        .await;

    let ts = crate::store::now_secs();
    if fmt == "json" {
        let payload = serde_json::to_vec_pretty(&serde_json::json!({
            "exportedAt": ts,
            "total": total,
            "truncated": total > logs.len(),
            "logs": logs,
        }))
        .map_err(|e| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                e.to_string(),
            )
        })?;
        return Ok(download_response(
            "application/json; charset=utf-8",
            &format!("airhand-plus-connection-logs-{ts}.json"),
            payload,
        ));
    }

    let mut csv = String::from(
        "\u{FEFF}id,sessionId,hostCode,hostDeviceId,hostUserId,hostName,controllerUserId,controllerName,controllerIp,sameAccount,guestThrottled,relayNodeId,relayNodeName,startedAt,endedAt,relayBytes,fileBytes,endReason\r\n",
    );
    for row in &logs {
        csv.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}\r\n",
            csv_cell(&row.id.to_string()),
            csv_cell(&row.session_id),
            csv_cell(&format!("{:06}", row.host_code)),
            csv_cell(row.host_device_id.as_deref().unwrap_or("")),
            csv_cell(row.host_user_id.as_deref().unwrap_or("")),
            csv_cell(&row.host_name),
            csv_cell(row.controller_user_id.as_deref().unwrap_or("")),
            csv_cell(&row.controller_name),
            csv_cell(&row.controller_ip),
            csv_cell(if row.same_account { "true" } else { "false" }),
            csv_cell(if row.guest_throttled { "true" } else { "false" }),
            csv_cell(row.relay_node_id.as_deref().unwrap_or("")),
            csv_cell(&row.relay_node_name),
            csv_cell(&row.started_at.to_string()),
            csv_cell(&row.ended_at.map_or_else(String::new, |v| v.to_string())),
            csv_cell(&row.relay_bytes.to_string()),
            csv_cell(&row.file_bytes.to_string()),
            csv_cell(row.end_reason.as_deref().unwrap_or("active")),
        ));
    }
    Ok(download_response(
        "text/csv; charset=utf-8",
        &format!("airhand-plus-connection-logs-{ts}.csv"),
        csv.into_bytes(),
    ))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EmailLogsQuery {
    q: Option<String>,
    to_email: Option<String>,
    purpose: Option<String>,
    status: Option<String>,
    from_ts: Option<String>,
    to_ts: Option<String>,
    limit: Option<String>,
    offset: Option<String>,
    format: Option<String>,
}

impl EmailLogsQuery {
    fn into_filter(
        self,
        default_limit: usize,
        max_limit: usize,
    ) -> Result<EmailLogFilter, ApiError> {
        let limit = parse_opt_usize(self.limit.as_deref(), "limit")?
            .unwrap_or(default_limit)
            .clamp(1, max_limit);
        let offset = parse_opt_usize(self.offset.as_deref(), "offset")?.unwrap_or(0);
        Ok(EmailLogFilter {
            query: clean_opt(self.q),
            to_email: clean_opt(self.to_email),
            purpose: clean_opt(self.purpose).filter(|p| p != "all"),
            status: clean_opt(self.status).filter(|s| s != "all"),
            from_ts: parse_opt_i64(self.from_ts.as_deref(), "fromTs")?,
            to_ts: parse_opt_i64(self.to_ts.as_deref(), "toTs")?,
            limit,
            offset,
        })
    }
}

pub async fn list_email_logs(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Query(q): Query<EmailLogsQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let filter = q.into_filter(50, 200)?;
    let (logs, total, summary) = state.store.list_email_logs_filtered(filter).await?;
    Ok(Json(serde_json::json!({
        "logs": logs,
        "total": total,
        "summary": summary,
    })))
}

pub async fn export_email_logs(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Query(mut q): Query<EmailLogsQuery>,
) -> Result<Response, ApiError> {
    let fmt = clean_opt(q.format.take())
        .unwrap_or_else(|| "csv".to_string())
        .to_ascii_lowercase();
    if fmt != "csv" && fmt != "json" {
        return Err(ApiError::bad_request(
            "invalid_format",
            "format must be csv or json",
        ));
    }
    q.limit = Some(EXPORT_MAX_ROWS.to_string());
    q.offset = Some("0".to_string());
    let filter = q.into_filter(EXPORT_MAX_ROWS, EXPORT_MAX_ROWS)?;
    let (logs, total, summary) = state.store.list_email_logs_filtered(filter).await?;

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_export_email_logs".into(),
            fmt.clone(),
            ctx.ip.to_string(),
            format!("exported {} of {total} email logs ({fmt})", logs.len()),
        )
        .await;

    let ts = crate::store::now_secs();
    if fmt == "json" {
        let payload = serde_json::to_vec_pretty(&serde_json::json!({
            "exportedAt": ts,
            "total": total,
            "summary": summary,
            "truncated": total > logs.len(),
            "logs": logs,
        }))
        .map_err(|e| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                e.to_string(),
            )
        })?;
        return Ok(download_response(
            "application/json; charset=utf-8",
            &format!("airhand-plus-email-logs-{ts}.json"),
            payload,
        ));
    }

    let mut csv = String::from(
        "\u{FEFF}id,createdAt,purpose,status,toEmail,fromEmail,subject,userId,username,ip,smtpHost,durationMs,errorMessage\r\n",
    );
    for row in &logs {
        csv.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{},{},{},{}\r\n",
            csv_cell(&row.id.to_string()),
            csv_cell(&row.created_at.to_string()),
            csv_cell(&row.purpose),
            csv_cell(&row.status),
            csv_cell(&row.to_email),
            csv_cell(&row.from_email),
            csv_cell(&row.subject),
            csv_cell(row.user_id.as_deref().unwrap_or("")),
            csv_cell(&row.username),
            csv_cell(&row.ip),
            csv_cell(&row.smtp_host),
            csv_cell(&row.duration_ms.to_string()),
            csv_cell(&row.error_message),
        ));
    }
    Ok(download_response(
        "text/csv; charset=utf-8",
        &format!("airhand-plus-email-logs-{ts}.csv"),
        csv.into_bytes(),
    ))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PurgeLogsRequest {
    target: Option<String>,
    older_than_days: Option<u64>,
}

pub async fn purge_logs(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    body: Option<Json<PurgeLogsRequest>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let req = body.map(|Json(b)| b).unwrap_or_default();
    let target = req.target.unwrap_or_else(|| "all".to_string());
    let res = state.store.purge_logs(&target, req.older_than_days).await?;

    let _ = state
        .store
        .write_audit(
            Some(admin.user_id),
            admin.username,
            "admin_purge_logs".into(),
            target,
            ctx.ip.to_string(),
            format!(
                "olderThanDays={:?}, deletedAudit={}, deletedConnections={}, deletedEmail={}",
                req.older_than_days, res.deleted_audit, res.deleted_connections, res.deleted_email
            ),
        )
        .await;

    Ok(Json(serde_json::json!(res)))
}

pub async fn storage_stats(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let stats = state.store.storage_stats().await?;
    Ok(Json(serde_json::json!(stats)))
}

fn clean_opt(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn parse_opt_usize(raw: Option<&str>, field: &str) -> Result<Option<usize>, ApiError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    s.parse::<usize>()
        .map(Some)
        .map_err(|_| ApiError::bad_request("invalid_query", format!("invalid {field}")))
}

fn parse_opt_u32(raw: Option<&str>, field: &str) -> Result<Option<u32>, ApiError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    s.parse::<u32>()
        .map(Some)
        .map_err(|_| ApiError::bad_request("invalid_query", format!("invalid {field}")))
}

fn parse_opt_i64(raw: Option<&str>, field: &str) -> Result<Option<i64>, ApiError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    s.parse::<i64>()
        .map(Some)
        .map_err(|_| ApiError::bad_request("invalid_query", format!("invalid {field}")))
}

fn parse_host_code(raw: &str) -> Result<u32, ApiError> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 6 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ApiError::bad_request(
            "invalid_host_code",
            "invalid host code",
        ));
    }
    s.parse::<u32>()
        .map_err(|_| ApiError::bad_request("invalid_host_code", "invalid host code"))
}

fn parse_session_id(raw: &str) -> Result<u64, ApiError> {
    let s = raw.trim();
    let clean = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    u64::from_str_radix(clean, 16)
        .map_err(|_| ApiError::bad_request("invalid_session_id", "invalid session id"))
}

fn dedupe_strings(items: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim().to_string();
        if !trimmed.is_empty() && !out.contains(&trimmed) {
            out.push(trimmed);
        }
    }
    out
}

fn paginate_vec<T>(items: Vec<T>, offset: usize, limit: usize) -> Vec<T> {
    items.into_iter().skip(offset).take(limit).collect()
}

pub(crate) fn csv_cell(raw: &str) -> String {
    let trimmed = raw.trim_start();
    let formula_prefix = raw.starts_with(['=', '+', '-', '@', '\t', '\r'])
        || trimmed.starts_with(['=', '+', '-', '@', '\t', '\r']);
    let escaped = if formula_prefix {
        format!("'{raw}")
    } else {
        raw.to_string()
    };
    let quoted = escaped.replace('"', "\"\"");
    format!("\"{quoted}\"")
}

fn download_response(content_type: &'static str, filename: &str, body: Vec<u8>) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        body,
    )
        .into_response()
}
