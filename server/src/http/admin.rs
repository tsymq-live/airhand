//! 管理后台 HTTP 接口：系统概览、用户与邀请码管理、设备解绑、会话强制踢下线、热配置及审计/连接日志。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::settings::SettingsUpdate;
use crate::store::OwnedDeviceRecord;

use super::auth::PaginationQuery;
use super::{AdminUser, ApiError, ClientCtx, HttpState};

pub async fn overview(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let stats = state.broker.stats();
    let online_hosts = state.broker.online_hosts_snapshot();
    let active_sessions = state.broker.active_sessions_snapshot();
    let (bandwidth_current_bps, bandwidth_history) = state.broker.bandwidth_snapshot();
    let user_count = state.store.user_count().await?;
    let bound_devices = state.store.list_all_bound_devices().await?;
    let settings = state.settings.snapshot().masked();

    Ok(Json(serde_json::json!({
        "uptimeSecs": state.broker.uptime_secs(),
        "certFingerprint": state.broker.cert_fingerprint(),
        "stats": {
            "hosts": stats.hosts,
            "sessions": stats.sessions,
            "starting": stats.starting,
            "fixed": stats.fixed,
            "retired": stats.retired,
        },
        "userCount": user_count,
        "boundDeviceCount": bound_devices.len(),
        "onlineHostCount": online_hosts.len(),
        "activeSessionCount": active_sessions.len(),
        "relayTotalBytes": state.broker.relay_total_bytes(),
        "relayedFileBytes": state.broker.relayed_file_bytes(),
        "bandwidthCurrentBps": bandwidth_current_bps,
        "bandwidthHistory": bandwidth_history,
        "settings": settings,
    })))
}

#[derive(Deserialize, Default)]
pub struct ListUsersQuery {
    q: Option<String>,
}

pub async fn list_users(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<ListUsersQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let users = state.store.list_users(query.q).await?;
    Ok(Json(serde_json::json!({ "users": users })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminCreateUserRequest {
    username: String,
    password: String,
    display_name: Option<String>,
    email: Option<String>,
    role: Option<String>,
}

pub async fn create_user(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Json(req): Json<AdminCreateUserRequest>,
) -> Result<Response, ApiError> {
    let user = state
        .store
        .admin_create_user(
            req.username,
            req.password,
            req.display_name,
            req.email,
            req.role,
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
        )
        .await?;

    if disabled_now {
        state.broker.disconnect_user(&id);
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

pub async fn list_devices(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let bound = state.store.list_all_bound_devices().await?;
    let live = state.broker.online_device_lives();
    let online_hosts = state.broker.online_hosts_snapshot();

    let bound_views: Vec<AdminBoundDeviceView> = bound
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
        "boundDevices": bound_views,
        "onlineHosts": online_hosts,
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

pub async fn list_sessions(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
) -> Json<serde_json::Value> {
    let sessions = state.broker.active_sessions_snapshot();
    Json(serde_json::json!({ "sessions": sessions }))
}

pub async fn kick_session(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let s = id.trim();
    let clean = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    let sid = u64::from_str_radix(clean, 16)
        .map_err(|_| ApiError::bad_request("invalid_session_id", "invalid session id"))?;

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
        "registrationMode={}, guestRelayKbps={}, fileLimit={:?}, guestFileLimit={:?}, oauth=[google:{}, github:{}, wechat:{}]",
        next.registration_mode.as_str(),
        next.guest_relay_kbps,
        next.file_limit_bytes,
        next.guest_file_limit_bytes,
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

pub async fn list_audit_logs(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Query(q): Query<PaginationQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let logs = state
        .store
        .list_audit_logs(q.limit.unwrap_or(50), q.offset.unwrap_or(0))
        .await?;
    Ok(Json(serde_json::json!({ "logs": logs })))
}

pub async fn list_connection_logs(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Query(q): Query<PaginationQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let logs = state
        .store
        .list_connection_logs(q.limit.unwrap_or(50), q.offset.unwrap_or(0))
        .await?;
    Ok(Json(serde_json::json!({ "logs": logs })))
}
