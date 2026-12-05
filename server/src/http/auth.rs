//! 注册、登录、登出、首次管理员初始化、桌面端 Ticket 登录、OAuth2 回调及个人中心接口。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header::{HeaderValue, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::auth::{OAuthMode, OAuthPending, PollTicketResult, TicketUser};
use crate::oauth::{self, OAuthProvider};

use super::{
    ApiError, AuthUser, ClientCtx, HttpState, clear_session_cookie_header, extract_session_token,
    set_session_cookie_header,
};

// ───────────────────────────── Health & Setup ─────────────────────────────

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OAuthStatus {
    google: bool,
    github: bool,
    wechat: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    ok: bool,
    version: &'static str,
    signal_version: u16,
    server_mode: crate::nodes::ServerMode,
    needs_setup: bool,
    registration_mode: crate::settings::RegistrationMode,
    file_limit_bytes: Option<u64>,
    guest_file_limit_bytes: Option<u64>,
    guest_relay_kbps: u64,
    public_api_url: Option<String>,
    oauth: OAuthStatus,
}

pub async fn health(State(state): State<HttpState>) -> Result<Json<HealthResponse>, ApiError> {
    let needs_setup = state.store.needs_setup().await?;
    let snap = state.settings.snapshot();
    Ok(Json(HealthResponse {
        ok: true,
        version: env!("CARGO_PKG_VERSION"),
        signal_version: airhand_proto::SIGNAL_VERSION,
        server_mode: state.broker.mode(),
        needs_setup,
        registration_mode: snap.registration_mode,
        file_limit_bytes: snap.file_limit_bytes,
        guest_file_limit_bytes: snap.guest_file_limit_bytes,
        guest_relay_kbps: snap.guest_relay_kbps,
        public_api_url: snap.public_api_url,
        oauth: OAuthStatus {
            google: snap.oauth_google.is_configured(),
            github: snap.oauth_github.is_configured(),
            wechat: snap.oauth_wechat.is_configured(),
        },
    }))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupStatusResponse {
    needs_setup: bool,
}

pub async fn setup_status(
    State(state): State<HttpState>,
) -> Result<Json<SetupStatusResponse>, ApiError> {
    Ok(Json(SetupStatusResponse {
        needs_setup: state.store.needs_setup().await?,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupRequest {
    username: String,
    password: String,
    display_name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthSessionResponse {
    user: crate::store::UserRecord,
    session_token: String,
    session: crate::store::UserSessionView,
}

pub async fn complete_setup(
    State(state): State<HttpState>,
    ctx: ClientCtx,
    Json(req): Json<SetupRequest>,
) -> Result<Response, ApiError> {
    if state.auth_limiter.is_limited(ctx.ip) {
        return Err(ApiError::too_many_requests(
            "rate_limited",
            "too many failed attempts, please try again later",
        ));
    }

    let user = match state
        .store
        .complete_setup(req.username, req.password, req.display_name)
        .await
    {
        Ok(u) => u,
        Err(e) => {
            if !matches!(e, crate::store::StoreError::Internal(_)) {
                state.auth_limiter.record_failure(ctx.ip);
            }
            return Err(e.into());
        }
    };
    state.auth_limiter.reset(ctx.ip);

    let (token, session) = state
        .store
        .create_session(&user.id, "web", "Setup Wizard", &ctx.ip.to_string())
        .await?;
    let _ = state
        .store
        .write_audit(
            Some(user.id.clone()),
            user.username.clone(),
            "setup_admin".into(),
            user.id.clone(),
            ctx.ip.to_string(),
            "initial administrator created via setup wizard".into(),
        )
        .await;

    let cookie = set_session_cookie_header(&token, ctx.https);
    let body = Json(AuthSessionResponse {
        user,
        session_token: token,
        session,
    });
    Ok((StatusCode::CREATED, [(SET_COOKIE, cookie)], body).into_response())
}

// ───────────────────────────── Register, Login & Logout ─────────────────────────────

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisterRequest {
    username: String,
    password: String,
    display_name: Option<String>,
    invite_code: Option<String>,
    client_type: Option<String>,
    client_name: Option<String>,
    ticket_id: Option<String>,
}

pub async fn register(
    State(state): State<HttpState>,
    ctx: ClientCtx,
    Json(req): Json<RegisterRequest>,
) -> Result<Response, ApiError> {
    if state.auth_limiter.is_limited(ctx.ip) {
        return Err(ApiError::too_many_requests(
            "rate_limited",
            "too many failed attempts, please try again later",
        ));
    }

    let ticket_id = req
        .ticket_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(tid) = &ticket_id
        && !state.tickets.is_pending(tid)
    {
        return Err(ApiError::bad_request(
            "invalid_ticket",
            "login ticket is invalid or expired",
        ));
    }

    let user = match state
        .store
        .register_password_user(
            req.username,
            req.password,
            req.display_name,
            req.invite_code,
        )
        .await
    {
        Ok(u) => u,
        Err(e) => {
            if !matches!(e, crate::store::StoreError::Internal(_)) {
                state.auth_limiter.record_failure(ctx.ip);
            }
            return Err(e.into());
        }
    };
    state.auth_limiter.reset(ctx.ip);

    let client_type = req
        .client_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(if ticket_id.is_some() {
            "desktop"
        } else {
            "web"
        });
    let client_name = req
        .client_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Web Browser");

    let (token, session) = state
        .store
        .create_session(&user.id, client_type, client_name, &ctx.ip.to_string())
        .await?;

    if let Some(tid) = ticket_id {
        let approved = state.tickets.approve(
            &tid,
            token.clone(),
            TicketUser {
                id: user.id.clone(),
                username: user.username.clone(),
                display_name: user.display_name.clone(),
                role: user.role.clone(),
            },
        );
        if !approved {
            let _ = state.store.revoke_session(&user.id, &session.id).await;
            return Err(ApiError::bad_request(
                "invalid_ticket",
                "login ticket expired before completion",
            ));
        }
    }

    let cookie = set_session_cookie_header(&token, ctx.https);
    let body = Json(AuthSessionResponse {
        user,
        session_token: token,
        session,
    });
    Ok((StatusCode::CREATED, [(SET_COOKIE, cookie)], body).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginRequest {
    username: String,
    password: String,
    client_type: Option<String>,
    client_name: Option<String>,
    ticket_id: Option<String>,
}

pub async fn login(
    State(state): State<HttpState>,
    ctx: ClientCtx,
    Json(req): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    if state.auth_limiter.is_limited(ctx.ip) {
        return Err(ApiError::too_many_requests(
            "rate_limited",
            "too many failed login attempts, please try again later",
        ));
    }

    let ticket_id = req
        .ticket_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(tid) = &ticket_id
        && !state.tickets.is_pending(tid)
    {
        return Err(ApiError::bad_request(
            "invalid_ticket",
            "login ticket is invalid or expired",
        ));
    }

    let user = match state
        .store
        .authenticate_password(req.username, req.password)
        .await
    {
        Ok(u) => u,
        Err(e) => {
            if !matches!(e, crate::store::StoreError::Internal(_)) {
                state.auth_limiter.record_failure(ctx.ip);
            }
            return Err(e.into());
        }
    };
    state.auth_limiter.reset(ctx.ip);

    let client_type = req
        .client_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(if ticket_id.is_some() {
            "desktop"
        } else {
            "web"
        });
    let client_name = req
        .client_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Web Browser");

    let (token, session) = state
        .store
        .create_session(&user.id, client_type, client_name, &ctx.ip.to_string())
        .await?;

    if let Some(tid) = ticket_id {
        let approved = state.tickets.approve(
            &tid,
            token.clone(),
            TicketUser {
                id: user.id.clone(),
                username: user.username.clone(),
                display_name: user.display_name.clone(),
                role: user.role.clone(),
            },
        );
        if !approved {
            let _ = state.store.revoke_session(&user.id, &session.id).await;
            return Err(ApiError::bad_request(
                "invalid_ticket",
                "login ticket expired before completion",
            ));
        }
    }

    let cookie = set_session_cookie_header(&token, ctx.https);
    let body = Json(AuthSessionResponse {
        user,
        session_token: token,
        session,
    });
    Ok(([(SET_COOKIE, cookie)], body).into_response())
}

pub async fn logout(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    ctx: ClientCtx,
) -> Result<Response, ApiError> {
    state
        .store
        .revoke_session(&user.user_id, &user.session_id)
        .await?;
    state
        .broker
        .disconnect_user_session(&user.user_id, &user.session_id);
    let cookie = clear_session_cookie_header(ctx.https);
    Ok((
        [(SET_COOKIE, cookie)],
        Json(serde_json::json!({ "ok": true })),
    )
        .into_response())
}

pub async fn me(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let record = state.store.get_user(&user.user_id).await?;
    Ok(Json(serde_json::json!({ "user": record })))
}

// ───────────────────────────── Desktop Login Ticket ─────────────────────────────

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CreateTicketRequest {
    client_name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateTicketResponse {
    ticket_id: String,
    poll_secret: String,
    expires_in_secs: u64,
}

pub async fn create_ticket(
    State(state): State<HttpState>,
    body: Option<Json<CreateTicketRequest>>,
) -> Result<Response, ApiError> {
    let client_name = body
        .and_then(|Json(b)| b.client_name)
        .unwrap_or_else(|| "Airhand Desktop".into())
        .trim()
        .chars()
        .take(64)
        .collect::<String>();
    let (ticket_id, poll_secret) = state.tickets.create(client_name);
    Ok((
        StatusCode::CREATED,
        Json(CreateTicketResponse {
            ticket_id,
            poll_secret,
            expires_in_secs: 300,
        }),
    )
        .into_response())
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PollTicketQuery {
    poll_secret: Option<String>,
}

pub async fn poll_ticket(
    State(state): State<HttpState>,
    Path(id): Path<String>,
    Query(q): Query<PollTicketQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let secret = headers
        .get("x-poll-secret")
        .and_then(|v| v.to_str().ok())
        .or(q.poll_secret.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::unauthorized("missing_poll_secret", "missing pollSecret"))?;

    match state.tickets.poll(&id, secret) {
        PollTicketResult::NotFound => Err(ApiError::not_found(
            "ticket_not_found",
            "login ticket not found or expired",
        )),
        PollTicketResult::Unauthorized => Err(ApiError::unauthorized(
            "invalid_poll_secret",
            "invalid poll secret",
        )),
        PollTicketResult::Pending => Ok(Json(serde_json::json!({ "status": "pending" }))),
        PollTicketResult::Approved { token, user } => Ok(Json(serde_json::json!({
            "status": "approved",
            "token": token,
            "user": user,
        }))),
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ApproveTicketRequest {
    client_name: Option<String>,
}

pub async fn approve_ticket(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    ctx: ClientCtx,
    Path(id): Path<String>,
    body: Option<Json<ApproveTicketRequest>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !state.tickets.is_pending(&id) {
        return Err(ApiError::not_found(
            "ticket_not_found",
            "login ticket not found or expired",
        ));
    }
    let client_name = body
        .and_then(|Json(b)| b.client_name)
        .unwrap_or_else(|| "Airhand Desktop".into());
    let (token, session) = state
        .store
        .create_session(&user.user_id, "desktop", &client_name, &ctx.ip.to_string())
        .await?;
    let approved = state.tickets.approve(
        &id,
        token,
        TicketUser {
            id: user.user_id.clone(),
            username: user.username.clone(),
            display_name: user.display_name.clone(),
            role: user.role.clone(),
        },
    );
    if !approved {
        let _ = state.store.revoke_session(&user.user_id, &session.id).await;
        return Err(ApiError::not_found(
            "ticket_not_found",
            "login ticket expired before approval",
        ));
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ───────────────────────────── OAuth2 Flow ─────────────────────────────

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OAuthStartQuery {
    mode: Option<String>,
    ticket_id: Option<String>,
    invite_code: Option<String>,
    redirect: Option<String>,
    format: Option<String>,
}

fn validate_safe_redirect(redirect: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(raw) = redirect
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    if !raw.starts_with('/') || raw.starts_with("//") || raw.contains('\r') || raw.contains('\n') {
        return Err(ApiError::bad_request(
            "invalid_redirect",
            "redirect must be a relative path starting with '/'",
        ));
    }
    Ok(Some(raw))
}

fn is_safe_host_header(host: &str) -> bool {
    !host.is_empty()
        && !host
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '/' | '\\' | '@' | '?' | '#' | '<' | '>'))
}

fn oauth_callback_uri(
    snap: &crate::settings::Settings,
    ctx: &ClientCtx,
    provider: OAuthProvider,
) -> Result<String, ApiError> {
    if let Some(base) = snap
        .public_api_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok(format!(
            "{}/api/auth/oauth/{}/callback",
            base.trim_end_matches('/'),
            provider.as_str()
        ));
    }
    let host = ctx.host.as_deref().unwrap_or("").trim();
    if !is_safe_host_header(host) {
        return Err(ApiError::bad_request(
            "missing_api_url",
            "cannot infer OAuth callback URL; configure publicApiUrl or send a valid Host header",
        ));
    }
    let scheme = if ctx.https { "https" } else { "http" };
    Ok(format!(
        "{scheme}://{host}/api/auth/oauth/{}/callback",
        provider.as_str()
    ))
}

pub async fn oauth_start(
    State(state): State<HttpState>,
    Path(provider_raw): Path<String>,
    Query(q): Query<OAuthStartQuery>,
    ctx: ClientCtx,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let provider = OAuthProvider::parse(&provider_raw)
        .ok_or_else(|| ApiError::not_found("unknown_oauth_provider", "unknown OAuth provider"))?;

    let snap = state.settings.snapshot();
    let cfg = provider.config(&snap);
    if !cfg.is_configured() {
        return Err(ApiError::bad_request(
            "oauth_disabled",
            format!("{} OAuth is not enabled on this server", provider.as_str()),
        ));
    }

    let mode = match q.mode.as_deref().map(str::trim) {
        None | Some("") | Some("login") => OAuthMode::Login,
        Some("link") => {
            let (tok, _) = extract_session_token(&headers).ok_or_else(|| {
                ApiError::unauthorized("unauthorized", "sign in required to link OAuth provider")
            })?;
            let user = state.store.verify_user_token(&tok).await?.ok_or_else(|| {
                ApiError::unauthorized("unauthorized", "invalid or expired session")
            })?;
            OAuthMode::Link {
                user_id: user.user_id,
            }
        }
        Some(_) => {
            return Err(ApiError::bad_request(
                "invalid_oauth_mode",
                "mode must be 'login' or 'link'",
            ));
        }
    };

    let ticket_id = q
        .ticket_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if matches!(mode, OAuthMode::Link { .. }) && ticket_id.is_some() {
        return Err(ApiError::bad_request(
            "invalid_oauth_mode",
            "ticketId cannot be combined with mode=link",
        ));
    }
    if let Some(tid) = &ticket_id
        && !state.tickets.is_pending(tid)
    {
        return Err(ApiError::bad_request(
            "invalid_ticket",
            "login ticket is invalid or expired",
        ));
    }

    let redirect = validate_safe_redirect(q.redirect)?;
    let redirect_uri = oauth_callback_uri(&snap, &ctx, provider)?;
    let invite_code = q
        .invite_code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let oauth_state = state.oauth_states.insert(OAuthPending {
        provider,
        mode,
        ticket_id,
        invite_code,
        redirect,
        redirect_uri: redirect_uri.clone(),
        created_at: std::time::Instant::now(),
    });

    let authorize_url = oauth::authorization_url(provider, cfg, &redirect_uri, &oauth_state)
        .map_err(|e| ApiError::bad_request("oauth_config_error", e.to_string()))?;

    if q.format.as_deref() == Some("json") {
        return Ok(Json(serde_json::json!({
            "authorizeUrl": authorize_url,
            "state": oauth_state,
            "redirectUri": redirect_uri,
        }))
        .into_response());
    }

    let loc = HeaderValue::from_str(&authorize_url)
        .map_err(|_| ApiError::bad_request("invalid_redirect", "invalid OAuth redirect URL"))?;
    Ok((StatusCode::FOUND, [(LOCATION, loc)]).into_response())
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OAuthCallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

pub async fn oauth_callback(
    State(state): State<HttpState>,
    Path(provider_raw): Path<String>,
    Query(q): Query<OAuthCallbackQuery>,
    ctx: ClientCtx,
) -> Result<Response, ApiError> {
    let provider = OAuthProvider::parse(&provider_raw)
        .ok_or_else(|| ApiError::not_found("unknown_oauth_provider", "unknown OAuth provider"))?;

    if let Some(err) = q.error.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let desc = q.error_description.as_deref().unwrap_or(err);
        return Err(ApiError::bad_request(
            "oauth_provider_error",
            format!("OAuth authorization failed: {desc}"),
        ));
    }

    let state_param = q
        .state
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::bad_request("invalid_oauth_state", "missing OAuth state"))?;
    let code = q
        .code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::bad_request("missing_oauth_code", "missing OAuth code"))?;

    let pending = state
        .oauth_states
        .take(state_param)
        .filter(|p| p.provider == provider)
        .ok_or_else(|| {
            ApiError::bad_request("invalid_oauth_state", "OAuth state is invalid or expired")
        })?;

    let snap = state.settings.snapshot();
    let cfg = provider.config(&snap);
    if !cfg.is_configured() {
        return Err(ApiError::bad_request(
            "oauth_disabled",
            "OAuth provider is no longer enabled",
        ));
    }

    let profile = oauth::exchange_code(
        &state.http_client,
        provider,
        cfg,
        &pending.redirect_uri,
        code,
    )
    .await
    .map_err(|e| {
        warn!(
            "OAuth code exchange failed for {}: {e:#}",
            provider.as_str()
        );
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "oauth_exchange_failed",
            "failed to verify authorization code with OAuth provider",
        )
    })?;

    match pending.mode {
        OAuthMode::Link { user_id } => {
            state.store.link_oauth_identity(&user_id, profile).await?;
            if let Some(redir) = pending.redirect {
                let loc = HeaderValue::from_str(&redir).map_err(|_| {
                    ApiError::bad_request("invalid_redirect", "invalid redirect path")
                })?;
                return Ok((StatusCode::FOUND, [(LOCATION, loc)]).into_response());
            }
            return Ok(Html(oauth_done_html(
                "Account Linked",
                "Your third-party identity has been linked. You can return to Airhand.",
            ))
            .into_response());
        }
        OAuthMode::Login => {
            let user = match state.store.find_oauth_user(&profile).await? {
                Some(u) => u,
                None => {
                    state
                        .store
                        .register_oauth_user(profile, pending.invite_code)
                        .await?
                }
            };

            if let Some(tid) = pending.ticket_id {
                let (token, session) = state
                    .store
                    .create_session(
                        &user.id,
                        "desktop",
                        "Airhand Desktop (OAuth)",
                        &ctx.ip.to_string(),
                    )
                    .await?;
                let approved = state.tickets.approve(
                    &tid,
                    token,
                    TicketUser {
                        id: user.id.clone(),
                        username: user.username.clone(),
                        display_name: user.display_name.clone(),
                        role: user.role.clone(),
                    },
                );
                if !approved {
                    let _ = state.store.revoke_session(&user.id, &session.id).await;
                    return Err(ApiError::bad_request(
                        "invalid_ticket",
                        "desktop login ticket expired; please restart login from Airhand",
                    ));
                }
                return Ok(Html(oauth_done_html(
                    "Sign-in Complete",
                    "You are signed in. You may close this browser tab and return to the Airhand app.",
                ))
                .into_response());
            }

            let (token, _session) = state
                .store
                .create_session(&user.id, "web", "Web Browser (OAuth)", &ctx.ip.to_string())
                .await?;
            let cookie = set_session_cookie_header(&token, ctx.https);
            if let Some(redir) = pending.redirect {
                let loc = HeaderValue::from_str(&redir).map_err(|_| {
                    ApiError::bad_request("invalid_redirect", "invalid redirect path")
                })?;
                return Ok(
                    (StatusCode::FOUND, [(SET_COOKIE, cookie), (LOCATION, loc)]).into_response()
                );
            }
            return Ok((
                [(SET_COOKIE, cookie)],
                Html(oauth_done_html(
                    "Sign-in Complete",
                    "You are now signed in to Airhand.",
                )),
            )
                .into_response());
        }
    }
}

fn oauth_done_html(title: &str, body: &str) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title>
<style>
  body {{ font-family: system-ui, -apple-system, sans-serif; max-width: 480px; margin: 72px auto; padding: 0 20px; color: #1f2328; background: #f6f8fa; }}
  .card {{ background: #fff; border: 1px solid #d0d7de; border-radius: 12px; padding: 28px; text-align: center; }}
  h1 {{ margin-top: 0; font-size: 1.3rem; color: #1a7f37; }}
  p {{ color: #57606a; line-height: 1.6; }}
</style>
</head>
<body>
  <div class="card">
    <h1>{title}</h1>
    <p>{body}</p>
  </div>
</body>
</html>"#
    )
}

// ───────────────────────────── Self-Service Account Portal ─────────────────────────────

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProfileRequest {
    display_name: Option<String>,
    email: Option<String>,
}

pub async fn update_profile(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Json(req): Json<UpdateProfileRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let updated = state
        .store
        .update_profile(&user.user_id, req.display_name, req.email)
        .await?;
    Ok(Json(serde_json::json!({ "user": updated })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangePasswordRequest {
    current_password: Option<String>,
    new_password: String,
}

pub async fn change_password(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Json(req): Json<ChangePasswordRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state
        .store
        .change_password(&user.user_id, req.current_password, req.new_password)
        .await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn list_oauth(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let identities = state.store.list_oauth_identities(&user.user_id).await?;
    Ok(Json(serde_json::json!({ "identities": identities })))
}

pub async fn unlink_oauth(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path(provider_raw): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let provider = OAuthProvider::parse(&provider_raw)
        .ok_or_else(|| ApiError::not_found("unknown_oauth_provider", "unknown OAuth provider"))?;
    state
        .store
        .unlink_oauth_identity(&user.user_id, provider)
        .await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn list_sessions(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let sessions = state
        .store
        .list_user_sessions(&user.user_id, &user.session_id)
        .await?;
    Ok(Json(serde_json::json!({ "sessions": sessions })))
}

pub async fn revoke_session(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let deleted = state.store.revoke_session(&user.user_id, &id).await?;
    if !deleted {
        return Err(ApiError::not_found(
            "session_not_found",
            "session not found",
        ));
    }
    state.broker.disconnect_user_session(&user.user_id, &id);
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PaginationQuery {
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

pub async fn list_connections(
    State(state): State<HttpState>,
    AuthUser(user): AuthUser,
    Query(q): Query<PaginationQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let limit = q.limit.unwrap_or(50);
    let offset = q.offset.unwrap_or(0);
    let logs = state
        .store
        .list_user_connection_logs(&user.user_id, limit, offset)
        .await?;
    Ok(Json(serde_json::json!({ "logs": logs })))
}
