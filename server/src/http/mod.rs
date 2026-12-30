mod admin;
mod subscriptions;
mod tickets;
mod auth;
mod devices;
mod nodes;
mod payments;
mod releases;
pub mod tls_dual;

#[cfg(test)]
mod tests;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, HOST, HeaderName, HeaderValue, ORIGIN, REFERER,
};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{any, delete, get, patch, post, put};
use axum::{Json, Router};
use serde::Serialize;
use tower_http::services::{ServeDir, ServeFile};
use tracing::error;

use crate::auth::{
    AuthRateLimiter, EmailSendRateLimiter, LoginChallengeStore, LoginTicketStore, OAuthStateStore,
    USER_SESSION_TTL_SECS,
};
use crate::broker::Broker;
use crate::settings::RuntimeSettings;
use crate::store::{Store, StoreError, VerifiedUser};

use self::tls_dual::Conn;

pub const SESSION_COOKIE_NAME: &str = "airhand_session";
pub const OAUTH_STATE_COOKIE_NAME: &str = "airhand_oauth_state";

#[derive(Clone)]
pub struct HttpState {
    pub broker: Arc<Broker>,
    pub store: Arc<Store>,
    pub settings: Arc<RuntimeSettings>,
    pub tickets: Arc<LoginTicketStore>,
    pub login_challenges: Arc<LoginChallengeStore>,
    pub oauth_states: Arc<OAuthStateStore>,
    pub auth_limiter: Arc<AuthRateLimiter>,
    pub email_limiter: Arc<EmailSendRateLimiter>,
    pub http_client: reqwest::Client,
    pub release_cache: Arc<tokio::sync::RwLock<Option<releases::CachedRelease>>>,
    pub release_refresh_lock: Arc<tokio::sync::Mutex<()>>,
    pub settings_lock: Arc<tokio::sync::Mutex<()>>,
    pub http_cert_fp: String,
}

impl HttpState {
    pub fn new(broker: Arc<Broker>) -> Result<Self> {
        let http_cert_fp = broker.cert_fingerprint().to_string();
        let state = Self {
            store: broker.store().clone(),
            settings: broker.settings().clone(),
            broker,
            tickets: Arc::new(LoginTicketStore::default()),
            login_challenges: Arc::new(LoginChallengeStore::default()),
            oauth_states: Arc::new(OAuthStateStore::default()),
            auth_limiter: Arc::new(AuthRateLimiter::default()),
            email_limiter: Arc::new(EmailSendRateLimiter::default()),
            http_client: crate::oauth::build_http_client()?,
            release_cache: Arc::new(tokio::sync::RwLock::new(None)),
            release_refresh_lock: Arc::new(tokio::sync::Mutex::new(())),
            settings_lock: Arc::new(tokio::sync::Mutex::new(())),
            http_cert_fp,
        };
        payments::start_reconciliation(state.clone());
        Ok(state)
    }

    pub fn with_http_cert_fp(mut self, fp: String) -> Self {
        self.http_cert_fp = fp;
        self
    }

    pub fn cleanup_transient(&self) {
        self.tickets.cleanup();
        self.login_challenges.cleanup();
        self.oauth_states.cleanup();
        self.auth_limiter.cleanup();
        self.email_limiter.cleanup();
    }
}

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }

    pub fn unauthorized(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, code, message)
    }

    pub fn forbidden(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, code, message)
    }

    pub fn not_found(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, code, message)
    }

    pub fn too_many_requests(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, code, message)
    }
}

impl From<StoreError> for ApiError {
    fn from(err: StoreError) -> Self {
        match err {
            StoreError::BadRequest(c, m) => Self::new(StatusCode::BAD_REQUEST, c, m),
            StoreError::Unauthorized(c, m) => Self::new(StatusCode::UNAUTHORIZED, c, m),
            StoreError::Forbidden(c, m) => Self::new(StatusCode::FORBIDDEN, c, m),
            StoreError::NotFound(c, m) => Self::new(StatusCode::NOT_FOUND, c, m),
            StoreError::Conflict(c, m) => Self::new(StatusCode::CONFLICT, c, m),
            StoreError::Internal(e) => {
                error!("HTTP store internal error: {e:#}");
                Self::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal_error",
                    "internal server error",
                )
            }
        }
    }
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    error: &'a str,
    message: &'a str,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ErrorBody {
                error: self.code,
                message: &self.message,
            }),
        )
            .into_response()
    }
}

#[derive(Debug, Clone)]
pub struct ClientCtx {
    pub ip: IpAddr,
    pub https: bool,
    pub host: Option<String>,
}

impl<S> FromRequestParts<S> for ClientCtx
where
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let peer_ip = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(a)| a.ip().to_canonical());
        let direct_tls = parts.extensions.get::<Conn>().is_some_and(|c| c.tls);
        let trust_forwarded = peer_ip.is_some_and(|ip| ip.is_loopback());

        let ip = if trust_forwarded {
            extract_forwarded_ip(&parts.headers).unwrap_or_else(|| peer_ip.unwrap())
        } else {
            peer_ip.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))
        };

        let https = direct_tls
            || (trust_forwarded
                && parts
                    .headers
                    .get("x-forwarded-proto")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("https")));

        let host = if trust_forwarded {
            header_str(&parts.headers, "x-forwarded-host")
                .or_else(|| parts.headers.get(HOST).and_then(|v| v.to_str().ok()))
                .map(|s| s.trim().to_string())
        } else {
            parts
                .headers
                .get(HOST)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
        };

        Ok(Self { ip, https, host })
    }
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn extract_forwarded_ip(headers: &HeaderMap) -> Option<IpAddr> {
    if let Some(xff) = header_str(headers, "x-forwarded-for")
        && let Some(ip) = xff
            .rsplit(',')
            .find_map(|part| part.trim().parse::<IpAddr>().ok())
    {
        return Some(ip.to_canonical());
    }
    if let Some(real) = header_str(headers, "x-real-ip")
        && let Ok(ip) = real.trim().parse::<IpAddr>()
    {
        return Some(ip.to_canonical());
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AuthSource {
    Bearer,
    Cookie,
}

fn extract_cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let cookie_hdr = headers
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())?;
    for part in cookie_hdr.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=')
            && k.trim() == name
        {
            let tok = v.trim();
            if !tok.is_empty() {
                return Some(tok.to_string());
            }
        }
    }
    None
}

pub(super) fn extract_oauth_state_cookie(headers: &HeaderMap) -> Option<String> {
    extract_cookie_value(headers, OAUTH_STATE_COOKIE_NAME)
}

fn extract_session_token(headers: &HeaderMap) -> Option<(String, AuthSource)> {
    if let Some(auth) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let auth = auth.trim();
        if let Some(rest) = auth
            .strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("bearer "))
        {
            let tok = rest.trim();
            if !tok.is_empty() {
                return Some((tok.to_string(), AuthSource::Bearer));
            }
        }
    }
    extract_cookie_value(headers, SESSION_COOKIE_NAME).map(|tok| (tok, AuthSource::Cookie))
}

fn is_unsafe_method(m: &Method) -> bool {
    matches!(
        *m,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    )
}

fn verify_same_origin_url(raw: &str, ctx: &ClientCtx, label: &str) -> Result<(), ApiError> {
    let parsed = url::Url::parse(raw.trim())
        .map_err(|_| ApiError::forbidden("csrf_failed", format!("invalid {label} header")))?;
    let expected_scheme = if ctx.https { "https" } else { "http" };
    if !parsed.scheme().eq_ignore_ascii_case(expected_scheme) {
        return Err(ApiError::forbidden(
            "csrf_failed",
            format!("{label} scheme does not match request scheme"),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| ApiError::forbidden("csrf_failed", format!("missing {label} host")))?;
    let authority = match parsed.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    };
    let req_host = ctx
        .host
        .as_deref()
        .ok_or_else(|| ApiError::forbidden("csrf_failed", "missing Host header"))?;
    let default_suffix = if ctx.https { ":443" } else { ":80" };
    let normalized_req_host = req_host.strip_suffix(default_suffix).unwrap_or(req_host);
    if authority.eq_ignore_ascii_case(normalized_req_host) {
        return Ok(());
    }
    Err(ApiError::forbidden(
        "csrf_failed",
        format!("{label} does not match Host"),
    ))
}

pub(super) fn verify_cookie_csrf_headers(headers: &HeaderMap, ctx: &ClientCtx) -> Result<(), ApiError> {
    // Browsers cannot send this non-simple header cross-origin unless the server
    // explicitly permits the preflight. Our API does not enable cross-origin
    // requests, so accept it as the CSRF signal even when a reverse proxy rewrites
    // Host and makes the browser's Origin appear different from the backend Host.
    let has_xhr = headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| !v.trim().is_empty());
    if has_xhr {
        return Ok(());
    }
    if let Some(origin_raw) = headers.get(ORIGIN).and_then(|v| v.to_str().ok()) {
        return verify_same_origin_url(origin_raw, ctx, "Origin");
    }
    if let Some(referer_raw) = headers.get(REFERER).and_then(|v| v.to_str().ok()) {
        return verify_same_origin_url(referer_raw, ctx, "Referer");
    }
    Err(ApiError::forbidden(
        "csrf_failed",
        "cookie-authenticated write requires matching Origin, Referer, or X-Requested-With header",
    ))
}

fn verify_cookie_csrf(parts: &Parts, ctx: &ClientCtx) -> Result<(), ApiError> {
    verify_cookie_csrf_headers(&parts.headers, ctx)
}

#[derive(Debug, Clone)]
pub struct AuthUser(pub VerifiedUser);

impl FromRequestParts<HttpState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &HttpState,
    ) -> Result<Self, Self::Rejection> {
        let (tok, source) = extract_session_token(&parts.headers)
            .ok_or_else(|| ApiError::unauthorized("unauthorized", "authentication required"))?;

        if source == AuthSource::Cookie && is_unsafe_method(&parts.method) {
            let ctx = ClientCtx::from_request_parts(parts, state).await?;
            verify_cookie_csrf(parts, &ctx)?;
        }

        let user =
            state.store.verify_user_token(&tok).await?.ok_or_else(|| {
                ApiError::unauthorized("unauthorized", "invalid or expired session")
            })?;
        Ok(Self(user))
    }
}

#[derive(Debug, Clone)]
pub struct AdminUser(pub VerifiedUser);

impl FromRequestParts<HttpState> for AdminUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &HttpState,
    ) -> Result<Self, Self::Rejection> {
        let AuthUser(user) = AuthUser::from_request_parts(parts, state).await?;
        if user.role != "admin" {
            return Err(ApiError::forbidden(
                "admin_required",
                "administrator privileges required",
            ));
        }
        Ok(Self(user))
    }
}

pub(super) async fn write_admin_audit(
    state: &HttpState,
    admin: &VerifiedUser,
    ctx: &ClientCtx,
    action: &str,
    target: impl Into<String>,
    detail: impl Into<String>,
) {
    let _ = state
        .store
        .write_audit(
            Some(admin.user_id.clone()),
            admin.username.clone(),
            action.to_string(),
            target.into(),
            ctx.ip.to_string(),
            detail.into(),
        )
        .await;
}

pub fn set_session_cookie_header(token: &str, https: bool) -> HeaderValue {
    let secure = if https { "; Secure" } else { "" };
    let val = format!(
        "{SESSION_COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={USER_SESSION_TTL_SECS}{secure}"
    );
    HeaderValue::from_str(&val).expect("session token is ASCII safe")
}

pub fn clear_session_cookie_header(https: bool) -> HeaderValue {
    let secure = if https { "; Secure" } else { "" };
    let val = format!("{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}");
    HeaderValue::from_str(&val).expect("static clear cookie header")
}

pub fn set_oauth_state_cookie_header(nonce: &str, https: bool) -> HeaderValue {
    let secure = if https { "; Secure" } else { "" };
    let val = format!(
        "{OAUTH_STATE_COOKIE_NAME}={nonce}; Path=/api/auth/oauth; HttpOnly; SameSite=Lax; Max-Age=600{secure}"
    );
    HeaderValue::from_str(&val).expect("oauth state nonce is ASCII safe")
}

pub fn clear_oauth_state_cookie_header(https: bool) -> HeaderValue {
    let secure = if https { "; Secure" } else { "" };
    let val = format!(
        "{OAUTH_STATE_COOKIE_NAME}=; Path=/api/auth/oauth; HttpOnly; SameSite=Lax; Max-Age=0{secure}"
    );
    HeaderValue::from_str(&val).expect("static clear oauth state cookie header")
}

async fn security_headers(req: Request<axum::body::Body>, next: Next) -> Response {
    let path = req.uri().path();
    let is_api = path.starts_with("/api/");
    let is_immutable = !is_api && path.contains("/assets/");
    let is_public_media = !is_api && (path == "/icon.png" || path.starts_with("/screenshots/"));
    let direct_tls = req.extensions().get::<Conn>().is_some_and(|c| c.tls);
    let peer_loopback = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|ConnectInfo(a)| a.ip().to_canonical().is_loopback());
    let forwarded_https = peer_loopback
        && req
            .headers()
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("https"));
    let is_https = direct_tls || forwarded_https;

    let mut resp = next.run(req).await;
    if resp.status() == StatusCode::SWITCHING_PROTOCOLS {
        return resp;
    }
    let ok = resp.status() == StatusCode::OK;
    let is_html = resp
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("text/html"));
    let headers = resp.headers_mut();
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    headers.insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    if is_https {
        headers.insert(
            HeaderName::from_static("strict-transport-security"),
            HeaderValue::from_static("max-age=31536000; includeSubDomains"),
        );
    }
    headers.entry(CONTENT_SECURITY_POLICY).or_insert_with(|| {
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; font-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self' https://openapi.alipay.com https://openapi-sandbox.dl.alipaydev.com",
        )
    });
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static(if is_api {
            "no-store"
        } else if is_immutable {
            if ok && !is_html {
                "public, max-age=31536000, immutable"
            } else if is_html {
                "no-cache"
            } else {
                "no-store"
            }
        } else if is_public_media {
            if ok {
                "public, max-age=86400"
            } else {
                "no-store"
            }
        } else {
            "no-cache"
        }),
    );
    resp
}

async fn api_not_found() -> ApiError {
    ApiError::not_found("not_found", "API endpoint not found")
}

async fn index_placeholder(
    axum::extract::State(state): axum::extract::State<HttpState>,
) -> Result<Html<String>, ApiError> {
    let needs_setup = state.store.needs_setup().await?;
    let snap = state.settings.snapshot();
    let mode = snap.registration_mode.as_str();
    let setup_hint = if needs_setup {
        "<p class=\"warn\">Initial administrator setup has not been completed yet. Call <code>POST /api/setup</code> or complete the setup wizard in M2 UI.</p>"
    } else {
        "<p class=\"ok\">Administrator account is configured.</p>"
    };
    let html = format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Airhand Plus Server Control Plane</title>
<style>
  body {{ font-family: system-ui, -apple-system, sans-serif; max-width: 680px; margin: 48px auto; padding: 0 20px; color: #1f2328; background: #f6f8fa; }}
  .card {{ background: #fff; border: 1px solid #d0d7de; border-radius: 12px; padding: 24px; box-shadow: 0 1px 3px rgba(0,0,0,.04); }}
  h1 {{ margin-top: 0; font-size: 1.4rem; }}
  code {{ background: #eff1f3; padding: 2px 6px; border-radius: 4px; font-size: 0.9em; }}
  .ok {{ color: #1a7f37; font-weight: 500; }}
  .warn {{ color: #9a6700; font-weight: 500; }}
  ul {{ padding-left: 20px; line-height: 1.7; }}
</style>
</head>
<body>
  <div class="card">
    <h1>Airhand Plus Account &amp; Relay Control Plane</h1>
    <p>Server API backend is running (Signal protocol v{sig_ver}, registration mode: <code>{mode}</code>).</p>
    {setup_hint}
    <p>Build <code>admin/</code> or set <code>AIRHAND_HTTP_ROOT</code> to serve the official homepage at <code>/</code> and the Web Admin &amp; Account Portal at <code>/manage</code>.</p>
    <ul>
      <li><a href="/api/health">GET /api/health</a></li>
      <li><a href="/api/setup/status">GET /api/setup/status</a></li>
      <li><a href="/api/releases/latest">GET /api/releases/latest</a></li>
    </ul>
  </div>
</body>
</html>"#,
        sig_ver = airhand_proto::SIGNAL_VERSION,
        mode = mode,
        setup_hint = setup_hint
    );
    Ok(Html(html))
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn router(state: HttpState) -> Router {
    router_with_static(state, None)
}

pub fn router_with_static(state: HttpState, static_root: Option<PathBuf>) -> Router {
    let base = Router::new()
        .route("/api/health", get(auth::health))
        .route("/api/releases/latest", get(releases::latest))
        .route("/api/setup/status", get(auth::setup_status))
        .route("/api/setup", post(auth::complete_setup))
        .route("/api/auth/register", post(auth::register))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/login/verify", post(auth::verify_login_email))
        .route("/api/auth/email/send-code", post(auth::send_email_code))
        .route(
            "/api/auth/password-reset/confirm",
            post(auth::confirm_password_reset),
        )
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/auth/me", get(auth::me))
        .route("/api/auth/ticket", post(auth::create_ticket))
        .route("/api/auth/ticket/{id}", get(auth::poll_ticket))
        .route("/api/auth/ticket/{id}/approve", post(auth::approve_ticket))
        .route(
            "/api/auth/oauth/{provider}/start",
            get(auth::oauth_start).post(auth::oauth_start),
        )
        .route(
            "/api/auth/oauth/{provider}/callback",
            get(auth::oauth_callback),
        )
        .route("/api/account/profile", patch(auth::update_profile))
        .route("/api/account/email/send-code", post(auth::account_send_email_code))
        .route("/api/account/email/verify", post(auth::account_verify_email))
        .route("/api/account/password", post(auth::change_password))
        .route("/api/account/oauth", get(auth::list_oauth))
        .route("/api/account/oauth/{provider}", delete(auth::unlink_oauth))
        .route("/api/account/sessions", get(auth::list_sessions))
        .route("/api/account/sessions/{id}", delete(auth::revoke_session))
        .route("/api/account/connections", get(auth::list_connections))
        .route(
            "/api/account/subscription",
            get(subscriptions::account_subscription),
        )
        .route("/api/account/payment-plans", get(payments::list_paid_plans))
        .route("/api/account/payments/checkout", post(payments::checkout))
        .route("/api/account/payments/order", get(payments::order_status))
        .route("/api/account/payments/orders/{out_trade_no}/close", post(payments::close_order))
        .route("/api/account/payments/notify", post(payments::notify))
        .route("/api/account/payments/return", get(payments::payment_return))
        .route("/api/admin/payments/orders/{out_trade_no}/refund", get(payments::admin_refund_query).post(payments::admin_refund))
        .route("/api/devices", get(devices::list_devices))
        .route("/api/devices/owned/{id}/wake", post(devices::wake_device))
        .route("/api/devices/bind", post(devices::bind_device))
        .route(
            "/api/devices/owned/{id}",
            patch(devices::update_owned).delete(devices::unbind_owned),
        )
        .route("/api/devices/saved", post(devices::upsert_saved))
        .route(
            "/api/devices/saved/{id}",
            patch(devices::update_saved).delete(devices::delete_saved),
        )
        .route("/api/devices/groups", post(devices::create_group))
        .route(
            "/api/devices/groups/{id}",
            patch(devices::update_group).delete(devices::delete_group),
        )
        .route("/api/admin/overview", get(admin::overview))
        .route(
            "/api/admin/plans",
            get(subscriptions::list_plans).post(subscriptions::create_plan),
        )
        .route(
            "/api/admin/plans/{id}",
            patch(subscriptions::update_plan).delete(subscriptions::delete_plan),
        )
        .route(
            "/api/admin/plans/{id}/default",
            post(subscriptions::set_default_plan),
        )
        .route(
            "/api/admin/users",
            get(admin::list_users).post(admin::create_user),
        )
        .route("/api/admin/users/batch", post(admin::batch_users))
        .route(
            "/api/admin/users/{id}",
            patch(admin::update_user).delete(admin::delete_user),
        )
        .route("/api/admin/users/{id}/detail", get(admin::user_detail))
        .route(
            "/api/admin/users/{id}/subscription",
            put(subscriptions::assign_user_subscription)
                .delete(subscriptions::revoke_user_subscription),
        )
        .route(
            "/api/admin/users/{id}/revoke-sessions",
            post(admin::revoke_user_sessions),
        )
        .route(
            "/api/admin/users/{id}/sessions/{session_id}",
            delete(admin::revoke_single_user_session),
        )
        .route(
            "/api/admin/invites",
            get(admin::list_invites).post(admin::create_invite),
        )
        .route("/api/admin/invites/{code}", delete(admin::delete_invite))
        .route("/api/admin/devices", get(admin::list_devices))
        .route(
            "/api/admin/devices/batch-unbind",
            post(admin::batch_unbind_devices),
        )
        .route("/api/admin/devices/{id}", delete(admin::unbind_device))
        .route("/api/admin/hosts/{code}/detail", get(admin::host_detail))
        .route(
            "/api/admin/hosts/{code}/kick-sessions",
            post(admin::kick_host_sessions),
        )
        .route(
            "/api/admin/hosts/{code}/disconnect",
            post(admin::disconnect_host),
        )
        .route("/api/admin/sessions", get(admin::list_sessions))
        .route(
            "/api/admin/sessions/batch-kick",
            post(admin::batch_kick_sessions),
        )
        .route("/api/admin/sessions/{id}", delete(admin::kick_session))
        .route("/api/admin/sessions/{id}/debug", get(admin::session_debug))
        .route(
            "/api/admin/settings",
            get(admin::get_settings).put(admin::update_settings),
        )
        .route("/api/admin/settings/smtp/test", post(admin::test_smtp))
        .route("/api/admin/logs/audit", get(admin::list_audit_logs))
        .route(
            "/api/admin/logs/audit/export",
            get(admin::export_audit_logs),
        )
        .route(
            "/api/admin/logs/connections",
            get(admin::list_connection_logs),
        )
        .route(
            "/api/admin/logs/connections/export",
            get(admin::export_connection_logs),
        )
        .route("/api/admin/logs/email", get(admin::list_email_logs))
        .route(
            "/api/admin/logs/email/export",
            get(admin::export_email_logs),
        )
        .route("/api/admin/logs/purge", post(admin::purge_logs))
        .route("/api/admin/storage-stats", get(admin::storage_stats))
        .route("/api/internal/nodes/connect", get(nodes::ws_connect))
        .route(
            "/api/admin/nodes",
            get(nodes::list_nodes).post(nodes::create_node),
        )
        .route(
            "/api/admin/nodes/{id}",
            get(nodes::node_detail)
                .patch(nodes::update_node)
                .delete(nodes::delete_node),
        )
        .route("/api/admin/nodes/{id}/drain", post(nodes::set_drain))
        .route(
            "/api/admin/nodes/{id}/reset-token",
            post(nodes::reset_token),
        )
        .route("/api/tickets/summary", get(tickets::user_ticket_summary))
        .route(
            "/api/tickets/{id}",
            get(tickets::get_user_ticket).patch(tickets::update_user_ticket_status),
        )
        .route("/api/tickets/{id}/read", post(tickets::mark_user_ticket_read))
        .route(
            "/api/tickets/{id}/attachments/{att_id}",
            get(tickets::get_user_ticket_attachment),
        )
        .route("/api/admin/tickets", get(tickets::list_admin_tickets))
        .route(
            "/api/admin/tickets/summary",
            get(tickets::admin_ticket_summary),
        )
        .route(
            "/api/admin/tickets/{id}",
            get(tickets::get_admin_ticket)
                .patch(tickets::update_admin_ticket)
                .delete(tickets::delete_admin_ticket),
        )
        .route(
            "/api/admin/tickets/{id}/read",
            post(tickets::mark_admin_ticket_read),
        )
        .route(
            "/api/admin/tickets/{id}/attachments/{att_id}",
            get(tickets::get_admin_ticket_attachment),
        )
        .route("/api/{*rest}", any(api_not_found))
        .layer(axum::extract::DefaultBodyLimit::max(2 * 1024 * 1024));

    let ticket_upload_routes = Router::new()
        .route(
            "/api/tickets",
            get(tickets::list_user_tickets).post(tickets::create_ticket),
        )
        .route(
            "/api/tickets/{id}/messages",
            post(tickets::reply_user_ticket),
        )
        .route(
            "/api/admin/tickets/{id}/messages",
            post(tickets::reply_admin_ticket),
        )
        .layer(axum::extract::DefaultBodyLimit::max(4 * 1024 * 1024));

    let api_routes = base.merge(ticket_upload_routes);

    let routed = match static_root.filter(|dir| dir.join("index.html").is_file()) {
        Some(dir) => {
            let assets = ServeDir::new(dir.join("assets"));
            let spa = ServeDir::new(&dir).fallback(ServeFile::new(dir.join("index.html")));
            api_routes
                .nest_service("/assets", assets)
                .fallback_service(spa)
        }
        None => api_routes.route("/", get(index_placeholder)),
    };

    routed
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}
