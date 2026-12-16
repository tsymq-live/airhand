use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{
    ACCEPT_LANGUAGE, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Deserialize;

use crate::mailer::{self, EmailDispatch, EmailPurpose};
use crate::store::StoreError;
use crate::tickets::{
    AdminReplyTicketParams, AdminTicketListFilter, AdminUpdateTicketParams, CreateTicketParams,
    ReplyTicketParams, TicketAttachmentBlob, TicketAttachmentInput, TicketListFilter,
};

use super::{AdminUser, ApiError, AuthUser, ClientCtx, HttpState, write_admin_audit};

fn map_store_err(err: StoreError) -> ApiError {
    match err {
        StoreError::BadRequest("rate_limited", msg) => ApiError::too_many_requests("rate_limited", msg),
        other => ApiError::from(other),
    }
}

fn clean_opt(s: Option<String>) -> Option<String> {
    s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn parse_opt_usize(raw: Option<&str>, name: &str) -> Result<Option<usize>, ApiError> {
    let Some(v) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    v.parse::<usize>()
        .map(Some)
        .map_err(|_| ApiError::bad_request("invalid_param", format!("invalid {name}")))
}

fn detect_lang(explicit: Option<&str>, headers: &HeaderMap) -> Option<String> {
    if let Some(l) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(l.to_string());
    }
    headers
        .get(ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn resolve_portal_base(state: &HttpState, ctx: &ClientCtx) -> Option<String> {
    if let Some(url) = state.settings.snapshot().public_api_url {
        let trimmed = url.trim().trim_end_matches('/').to_string();
        if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
            return Some(trimmed);
        }
    }
    let host = ctx.host.as_deref()?.trim();
    if host.is_empty() || host.chars().any(char::is_whitespace) || host.chars().any(char::is_control) {
        return None;
    }
    let scheme = if ctx.https { "https" } else { "http" };
    Some(format!("{scheme}://{host}"))
}

#[allow(clippy::too_many_arguments)]
fn spawn_notify_admins_ticket(
    state: &HttpState,
    ctx: &ClientCtx,
    ticket_no: i64,
    subject: String,
    category: String,
    username: String,
    user_id: String,
    preview: String,
    is_new: bool,
    lang: Option<String>,
) {
    let smtp = state.settings.snapshot().smtp;
    if !smtp.is_configured() {
        return;
    }
    let store = state.store.clone();
    let portal_url = resolve_portal_base(state, ctx);
    let ip = ctx.ip.to_string();
    tokio::spawn(async move {
        let Ok(emails) = store.list_active_admin_emails().await else {
            return;
        };
        if emails.is_empty() {
            return;
        }
        let (mail_subject, text_body, html_body) = mailer::build_ticket_admin_email(
            ticket_no,
            &subject,
            &category,
            &username,
            &preview,
            is_new,
            portal_url.as_deref(),
            lang.as_deref(),
        );
        for to_email in emails {
            let _ = mailer::send_and_log(
                &store,
                &smtp,
                EmailDispatch {
                    purpose: EmailPurpose::TicketNotify,
                    to_email: &to_email,
                    subject: &mail_subject,
                    text_body: &text_body,
                    html_body: &html_body,
                    user_id: Some(user_id.clone()),
                    username: username.clone(),
                    ip: ip.clone(),
                },
            )
            .await;
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn spawn_notify_user_ticket_reply(
    state: &HttpState,
    ctx: &ClientCtx,
    ticket_id: String,
    ticket_no: i64,
    subject: String,
    admin_name: String,
    preview: String,
    status: String,
    lang: Option<String>,
) {
    let smtp = state.settings.snapshot().smtp;
    if !smtp.is_configured() {
        return;
    }
    let store = state.store.clone();
    let portal_url = resolve_portal_base(state, ctx);
    let ip = ctx.ip.to_string();
    tokio::spawn(async move {
        let Ok(Some((owner_id, owner_username, to_email))) =
            store.get_ticket_owner_email(ticket_id).await
        else {
            return;
        };
        let (mail_subject, text_body, html_body) = mailer::build_ticket_user_reply_email(
            ticket_no,
            &subject,
            &admin_name,
            &preview,
            &status,
            portal_url.as_deref(),
            lang.as_deref(),
        );
        let _ = mailer::send_and_log(
            &store,
            &smtp,
            EmailDispatch {
                purpose: EmailPurpose::TicketNotify,
                to_email: &to_email,
                subject: &mail_subject,
                text_body: &text_body,
                html_body: &html_body,
                user_id: Some(owner_id),
                username: owner_username,
                ip,
            },
        )
        .await;
    });
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ListUserTicketsQuery {
    pub status: Option<String>,
    pub q: Option<String>,
    pub limit: Option<String>,
    pub offset: Option<String>,
}

pub async fn list_user_tickets(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Query(query): Query<ListUserTicketsQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let filter = TicketListFilter {
        status: clean_opt(query.status),
        query: clean_opt(query.q),
        limit: parse_opt_usize(query.limit.as_deref(), "limit")?,
        offset: parse_opt_usize(query.offset.as_deref(), "offset")?.unwrap_or(0),
    };
    let res = state
        .store
        .list_user_tickets(user.user_id, filter)
        .await
        .map_err(map_store_err)?;
    Ok(Json(serde_json::to_value(res).map_err(|e| {
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", e.to_string())
    })?))
}

pub async fn user_ticket_summary(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let summary = state
        .store
        .get_user_ticket_summary(user.user_id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(serde_json::to_value(summary).map_err(|e| {
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", e.to_string())
    })?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTicketRequest {
    #[serde(default)]
    pub category: String,
    pub subject: String,
    pub body: String,
    #[serde(default)]
    pub client_platform: Option<String>,
    #[serde(default)]
    pub client_version: Option<String>,
    #[serde(default)]
    pub client_os: Option<String>,
    #[serde(default)]
    pub diagnostics_json: Option<String>,
    #[serde(default)]
    pub diagnostics_log: Option<String>,
    #[serde(default)]
    pub attachments: Vec<TicketAttachmentInput>,
    #[serde(default)]
    pub lang: Option<String>,
}

pub async fn create_ticket(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    ctx: ClientCtx,
    headers: HeaderMap,
    Json(req): Json<CreateTicketRequest>,
) -> Result<Response, ApiError> {
    let lang = detect_lang(req.lang.as_deref(), &headers);
    let username = user.username.clone();
    let user_id = user.user_id.clone();
    let params = CreateTicketParams {
        category: if req.category.trim().is_empty() {
            "other".to_string()
        } else {
            req.category
        },
        subject: req.subject,
        body: req.body,
        client_platform: req.client_platform.unwrap_or_default(),
        client_version: req.client_version.unwrap_or_default(),
        client_os: req.client_os.unwrap_or_default(),
        diagnostics_json: req.diagnostics_json.unwrap_or_default(),
        diagnostics_log: req.diagnostics_log.unwrap_or_default(),
        attachments: req.attachments,
    };
    let detail = state
        .store
        .create_ticket(user, params)
        .await
        .map_err(map_store_err)?;

    spawn_notify_admins_ticket(
        &state,
        &ctx,
        detail.summary.ticket_no,
        detail.summary.subject.clone(),
        detail.summary.category.clone(),
        username,
        user_id,
        detail.summary.last_message_preview.clone(),
        true,
        lang,
    );

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "ticket": detail })),
    )
        .into_response())
}

pub async fn get_user_ticket(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let detail = state
        .store
        .get_user_ticket_detail(user.user_id, id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(serde_json::json!({ "ticket": detail })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyTicketRequest {
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub attachments: Vec<TicketAttachmentInput>,
    #[serde(default)]
    pub lang: Option<String>,
}

pub async fn reply_user_ticket(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    ctx: ClientCtx,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<ReplyTicketRequest>,
) -> Result<Response, ApiError> {
    let lang = detect_lang(req.lang.as_deref(), &headers);
    let username = user.username.clone();
    let user_id = user.user_id.clone();
    let params = ReplyTicketParams {
        body: req.body,
        attachments: req.attachments,
    };
    let res = state
        .store
        .reply_user_ticket(user, id, params)
        .await
        .map_err(map_store_err)?;

    spawn_notify_admins_ticket(
        &state,
        &ctx,
        res.ticket.ticket_no,
        res.ticket.subject.clone(),
        res.ticket.category.clone(),
        username,
        user_id,
        res.ticket.last_message_preview.clone(),
        false,
        lang,
    );

    Ok((StatusCode::CREATED, Json(res)).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateUserTicketStatusRequest {
    pub status: String,
}

pub async fn update_user_ticket_status(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateUserTicketStatusRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let summary = state
        .store
        .update_user_ticket_status(user, id, req.status)
        .await
        .map_err(map_store_err)?;
    Ok(Json(serde_json::json!({ "ticket": summary })))
}

pub async fn mark_user_ticket_read(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let unread_count = state
        .store
        .mark_user_ticket_read(user.user_id, id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "unreadCount": unread_count,
    })))
}

#[derive(Deserialize, Default)]
pub struct AttachmentQuery {
    pub format: Option<String>,
}

fn attachment_into_response(blob: TicketAttachmentBlob, format: Option<&str>) -> Result<Response, ApiError> {
    if format.is_some_and(|f| f.trim().eq_ignore_ascii_case("json")) {
        let data_url = format!("data:{};base64,{}", blob.mime_type, BASE64.encode(&blob.data));
        return Ok(Json(serde_json::json!({
            "mimeType": blob.mime_type,
            "dataUrl": data_url,
        }))
        .into_response());
    }
    let ct = HeaderValue::from_str(&blob.mime_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, ct)
        .header(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"))
        .header(CONTENT_DISPOSITION, HeaderValue::from_static("inline"))
        .header(CACHE_CONTROL, HeaderValue::from_static("private, max-age=86400"))
        .body(Body::from(blob.data))
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", e.to_string()))?;
    let _ = &blob.filename;
    let _ = resp.headers_mut();
    Ok(resp)
}

pub async fn get_user_ticket_attachment(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path((id, att_id)): Path<(String, String)>,
    Query(q): Query<AttachmentQuery>,
) -> Result<Response, ApiError> {
    let blob = state
        .store
        .get_ticket_attachment_for_user(user.user_id, id, att_id)
        .await
        .map_err(map_store_err)?;
    attachment_into_response(blob, q.format.as_deref())
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ListAdminTicketsQuery {
    pub status: Option<String>,
    pub category: Option<String>,
    pub priority: Option<String>,
    pub unread_only: Option<String>,
    pub q: Option<String>,
    pub limit: Option<String>,
    pub offset: Option<String>,
}

pub async fn list_admin_tickets(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<ListAdminTicketsQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let unread_only = query
        .unread_only
        .as_deref()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let filter = AdminTicketListFilter {
        status: clean_opt(query.status),
        category: clean_opt(query.category).filter(|s| s != "all"),
        priority: clean_opt(query.priority).filter(|s| s != "all"),
        unread_only,
        query: clean_opt(query.q),
        limit: parse_opt_usize(query.limit.as_deref(), "limit")?,
        offset: parse_opt_usize(query.offset.as_deref(), "offset")?.unwrap_or(0),
    };
    let res = state
        .store
        .list_admin_tickets(filter)
        .await
        .map_err(map_store_err)?;
    Ok(Json(serde_json::to_value(res).map_err(|e| {
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", e.to_string())
    })?))
}

pub async fn admin_ticket_summary(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let stats = state
        .store
        .get_admin_ticket_stats()
        .await
        .map_err(map_store_err)?;
    Ok(Json(serde_json::to_value(stats).map_err(|e| {
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", e.to_string())
    })?))
}

pub async fn get_admin_ticket(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let detail = state
        .store
        .get_admin_ticket_detail(id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(serde_json::json!({ "ticket": detail })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminReplyTicketRequest {
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub is_internal: bool,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub attachments: Vec<TicketAttachmentInput>,
    #[serde(default)]
    pub lang: Option<String>,
}

pub async fn reply_admin_ticket(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<AdminReplyTicketRequest>,
) -> Result<Response, ApiError> {
    let lang = detect_lang(req.lang.as_deref(), &headers);
    let admin_clone = admin.clone();
    let params = AdminReplyTicketParams {
        body: req.body,
        is_internal: req.is_internal,
        status: req.status,
        attachments: req.attachments,
    };
    let res = state
        .store
        .reply_admin_ticket(admin, id.clone(), params)
        .await
        .map_err(map_store_err)?;

    write_admin_audit(
        &state,
        &admin_clone,
        &ctx,
        "admin_reply_ticket",
        res.ticket.id.clone(),
        format!(
            "ticketNo=#{}, internal={}, status={}",
            res.ticket.ticket_no, res.message.is_internal, res.ticket.status
        ),
    )
    .await;

    if !res.message.is_internal {
        spawn_notify_user_ticket_reply(
            &state,
            &ctx,
            id,
            res.ticket.ticket_no,
            res.ticket.subject.clone(),
            res.message.sender_name.clone(),
            res.message.body.clone(),
            res.ticket.status.clone(),
            lang,
        );
    }

    Ok((StatusCode::CREATED, Json(res)).into_response())
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AdminUpdateTicketRequest {
    pub status: Option<String>,
    pub priority: Option<String>,
    pub category: Option<String>,
}

pub async fn update_admin_ticket(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
    Json(req): Json<AdminUpdateTicketRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if req.status.is_none() && req.priority.is_none() && req.category.is_none() {
        return Err(ApiError::bad_request(
            "invalid_param",
            "at least one of status, priority, or category is required",
        ));
    }
    let admin_clone = admin.clone();
    let params = AdminUpdateTicketParams {
        status: req.status,
        priority: req.priority,
        category: req.category,
    };
    let summary = state
        .store
        .update_admin_ticket(admin, id, params)
        .await
        .map_err(map_store_err)?;
    write_admin_audit(
        &state,
        &admin_clone,
        &ctx,
        "admin_update_ticket",
        summary.id.clone(),
        format!(
            "ticketNo=#{}, status={}, priority={}, category={}",
            summary.ticket_no, summary.status, summary.priority, summary.category
        ),
    )
    .await;
    Ok(Json(serde_json::json!({ "ticket": summary })))
}

pub async fn mark_admin_ticket_read(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let stats = state
        .store
        .mark_admin_ticket_read(id)
        .await
        .map_err(map_store_err)?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "stats": stats,
    })))
}

pub async fn delete_admin_ticket(
    State(state): State<HttpState>,
    AdminUser(admin): AdminUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let ticket_no = state
        .store
        .delete_admin_ticket(id.clone())
        .await
        .map_err(map_store_err)?;
    write_admin_audit(
        &state,
        &admin,
        &ctx,
        "admin_delete_ticket",
        id,
        format!("ticketNo=#{ticket_no}"),
    )
    .await;
    Ok(Json(serde_json::json!({
        "ok": true,
        "ticketNo": ticket_no,
    })))
}

pub async fn get_admin_ticket_attachment(
    State(state): State<HttpState>,
    AdminUser(_admin): AdminUser,
    Path((id, att_id)): Path<(String, String)>,
    Query(q): Query<AttachmentQuery>,
) -> Result<Response, ApiError> {
    let blob = state
        .store
        .get_ticket_attachment_for_admin(id, att_id)
        .await
        .map_err(map_store_err)?;
    attachment_into_response(blob, q.format.as_deref())
}
