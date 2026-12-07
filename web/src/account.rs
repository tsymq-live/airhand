use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

use airhand_link::LinkConfig;
pub use airhand_link::account::{
    AccountError, AccountUser, DeviceGroup, LoginChallenge,
    ServerAuthInfo, resolve_api_url,
};
use airhand_link::account::{
    DeviceWrapper as SharedDeviceWrapper, GroupWrapper, HTTP_TIMEOUT, LoginResponse, MeResponse,
    PollTicketResponse, SavedWrapper as SharedSavedWrapper, ServerApiErrorBody, TicketResponse,
    TlsTrust, candidate_api_urls, error_from_status, looks_like_api_response, normalize_api_base,
    pinned_tls_config, tofu_tls_config, url_matches_relay_host,
    validate_path_segment as check_path_segment,
};
use airhand_link::net::Trust;
use axum::body::Bytes;
use axum::extract::{Path, Query, Request, State};
use axum::http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, COOKIE, HOST, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use http_body_util::{BodyExt, Full};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use rustls::{ALL_VERSIONS, ClientConfig, RootCertStore};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio_rustls::TlsConnector;

use crate::console;
use crate::http::{App, Conn};

const SESSION_COOKIE_NAME: &str = "airhand_web_sid";
const MAX_WEB_SESSIONS: usize = 256;

#[derive(Clone)]
pub struct WebSid(pub String);

pub type AccountState = airhand_link::account::AccountState<serde_json::Value>;
pub type BrowserLoginPoll = airhand_link::account::BrowserLoginPoll<serde_json::Value>;
pub type OwnedDevice = airhand_link::account::OwnedDevice<serde_json::Value>;
pub type SavedDevice = airhand_link::account::SavedDevice<serde_json::Value>;
pub type CloudDevicesSnapshot = airhand_link::account::CloudDevicesSnapshot<serde_json::Value>;
type DeviceWrapper = SharedDeviceWrapper<serde_json::Value>;
type SavedWrapper = SharedSavedWrapper<serde_json::Value>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserLoginStart {
    pub ticket_id: String,
    pub expires_in_secs: u64,
    pub login_url: String,
}

static WEBPKI_TLS_CONFIG: LazyLock<Arc<ClientConfig>> = LazyLock::new(|| {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Arc::new(
        ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(ALL_VERSIONS)
            .expect("all TLS versions")
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
});

enum HttpCallError {
    Status { status: u16, err: AccountError },
    Other(AccountError),
}

impl From<HttpCallError> for ApiRejection {
    fn from(value: HttpCallError) -> Self {
        match value {
            HttpCallError::Status { status, err } => ApiRejection {
                status: StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
                err,
            },
            HttpCallError::Other(err) => ApiRejection {
                status: StatusCode::BAD_GATEWAY,
                err,
            },
        }
    }
}

struct ApiRejection {
    status: StatusCode,
    err: AccountError,
}

impl IntoResponse for ApiRejection {
    fn into_response(self) -> Response {
        (self.status, Json(self.err)).into_response()
    }
}

impl From<AccountError> for ApiRejection {
    fn from(err: AccountError) -> Self {
        let status = match err.code.as_str() {
            "unauthorized" => StatusCode::UNAUTHORIZED,
            "forbidden" => StatusCode::FORBIDDEN,
            "not_found" | "ticket_expired" | "no_pending_ticket" => StatusCode::BAD_REQUEST,
            "invalid_server" => StatusCode::BAD_REQUEST,
            _ => StatusCode::BAD_REQUEST,
        };
        Self { status, err }
    }
}

enum TransportAttemptErr {
    Tls(String),
    Network(String),
}

async fn send_once<I>(
    io: I,
    host_header: &str,
    method: &Method,
    req_uri: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<Bytes>,
) -> Result<(u16, Bytes), TransportAttemptErr>
where
    I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(io))
        .await
        .map_err(|e| TransportAttemptErr::Network(e.to_string()))?;
    tokio::spawn(async move {
        let _ = conn.await;
    });

    let mut builder = hyper::Request::builder()
        .method(method.clone())
        .uri(req_uri)
        .header(HOST, host_header)
        .header(ACCEPT, "application/json");
    if let Some(tok) = token {
        builder = builder.header(AUTHORIZATION, format!("Bearer {tok}"));
    }
    if let Some((k, v)) = extra_header {
        builder = builder.header(k, v);
    }
    let payload = if let Some(bytes) = body {
        builder = builder.header(CONTENT_TYPE, "application/json");
        Full::new(bytes)
    } else {
        Full::new(Bytes::new())
    };
    let req = builder
        .body(payload)
        .map_err(|e| TransportAttemptErr::Network(e.to_string()))?;
    let resp = sender
        .send_request(req)
        .await
        .map_err(|e| TransportAttemptErr::Network(e.to_string()))?;
    let status = resp.status().as_u16();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .map_err(|e| TransportAttemptErr::Network(e.to_string()))?
        .to_bytes();
    Ok((status, bytes))
}

#[allow(clippy::too_many_arguments)]
async fn attempt_url(
    relay_server: &str,
    url: &str,
    trust: TlsTrust,
    method: &Method,
    path: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<Bytes>,
) -> Result<(u16, Bytes, Option<[u8; 32]>), TransportAttemptErr> {
    let uri: Uri = url
        .parse()
        .map_err(|e: axum::http::uri::InvalidUri| TransportAttemptErr::Network(e.to_string()))?;
    let is_https = uri
        .scheme_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("https"));
    let raw_host = uri
        .host()
        .ok_or_else(|| TransportAttemptErr::Network("missing URL host".into()))?;
    let bare_host = raw_host.trim_start_matches('[').trim_end_matches(']');
    let port = uri.port_u16().unwrap_or(if is_https { 443 } else { 80 });
    let connect_addr = if bare_host.contains(':') {
        format!("[{bare_host}]:{port}")
    } else {
        format!("{bare_host}:{port}")
    };
    let host_header = uri
        .authority()
        .map(|a| a.as_str().to_string())
        .unwrap_or_else(|| connect_addr.clone());
    let base_path = uri.path().trim_end_matches('/');
    let req_uri = format!("{base_path}{path}");

    tokio::time::timeout(HTTP_TIMEOUT, async {
        if !is_https {
            let tcp = TcpStream::connect(&connect_addr)
                .await
                .map_err(|e| TransportAttemptErr::Network(e.to_string()))?;
            let _ = tcp.set_nodelay(true);
            let (status, bytes) = send_once(
                tcp,
                &host_header,
                method,
                &req_uri,
                token,
                extra_header,
                body,
            )
            .await?;
            return Ok((status, bytes, None));
        }

        let sni: ServerName<'static> = ServerName::try_from(bare_host.to_string())
            .map_err(|_| TransportAttemptErr::Tls("invalid TLS server name".into()))?;
        let attempt_tls =
            |cfg: Arc<ClientConfig>, sni_name: ServerName<'static>, b: Option<Bytes>| async {
                let tcp = TcpStream::connect(&connect_addr)
                    .await
                    .map_err(|e| TransportAttemptErr::Network(e.to_string()))?;
                let _ = tcp.set_nodelay(true);
                let tls = TlsConnector::from(cfg)
                    .connect(sni_name, tcp)
                    .await
                    .map_err(|e| TransportAttemptErr::Tls(e.to_string()))?;
                send_once(tls, &host_header, method, &req_uri, token, extra_header, b).await
            };

        match attempt_tls(Arc::clone(&WEBPKI_TLS_CONFIG), sni.clone(), body.clone()).await {
            Ok((status, bytes)) => Ok((status, bytes, None)),
            Err(TransportAttemptErr::Tls(msg)) => match trust {
                TlsTrust::Pinned(fp) => {
                    let (status, bytes) = attempt_tls(pinned_tls_config(fp), sni, body).await?;
                    Ok((status, bytes, None))
                }
                TlsTrust::FirstUse if url_matches_relay_host(url, relay_server) => {
                    let (cfg, seen) = tofu_tls_config();
                    let (status, bytes) = attempt_tls(cfg, sni, body).await?;
                    let learned = *seen.lock().unwrap();
                    Ok((status, bytes, learned))
                }
                TlsTrust::FirstUse => Err(TransportAttemptErr::Tls(msg)),
            },
            Err(e) => Err(e),
        }
    })
    .await
    .map_err(|_| TransportAttemptErr::Network("request timed out".into()))?
}

#[allow(clippy::too_many_arguments)]
async fn request_raw(
    relay_server: &str,
    base_urls: &[String],
    trust: TlsTrust,
    learned_fp: &mut Option<[u8; 32]>,
    method: Method,
    path: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<&serde_json::Value>,
) -> Result<(u16, Bytes), HttpCallError> {
    let body_bytes = match body {
        Some(v) => Some(Bytes::from(serde_json::to_vec(v).map_err(|e| {
            HttpCallError::Other(AccountError::new("encode_error", e.to_string()))
        })?)),
        None => None,
    };
    let mut last_err = None;
    for base in base_urls {
        match attempt_url(
            relay_server,
            base,
            trust,
            &method,
            path,
            token,
            extra_header,
            body_bytes.clone(),
        )
        .await
        {
            Ok((status, bytes, tofu_fp)) => {
                let parsed = if status >= 400 {
                    serde_json::from_slice::<ServerApiErrorBody>(&bytes).ok()
                } else {
                    None
                };
                if let Some(fp) = tofu_fp
                    && looks_like_api_response(status, &bytes, parsed.as_ref())
                {
                    *learned_fp = Some(fp);
                }
                if status >= 400 {
                    return Err(HttpCallError::Status {
                        status,
                        err: error_from_status(status, parsed.as_ref()),
                    });
                }
                return Ok((status, bytes));
            }
            Err(TransportAttemptErr::Tls(msg)) => {
                last_err = Some(AccountError::new("tls_error", msg));
            }
            Err(TransportAttemptErr::Network(msg)) => {
                last_err = Some(AccountError::new("network_error", msg));
            }
        }
    }
    Err(HttpCallError::Other(last_err.unwrap_or_else(|| {
        AccountError::new("network_error", "request failed")
    })))
}

#[allow(clippy::too_many_arguments)]
async fn request_json<R: DeserializeOwned>(
    relay_server: &str,
    base_urls: &[String],
    trust: TlsTrust,
    learned_fp: &mut Option<[u8; 32]>,
    method: Method,
    path: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<&serde_json::Value>,
) -> Result<R, HttpCallError> {
    let (_status, bytes) = request_raw(
        relay_server,
        base_urls,
        trust,
        learned_fp,
        method,
        path,
        token,
        extra_header,
        body,
    )
    .await?;
    let payload = if bytes.is_empty() {
        b"{}".as_slice()
    } else {
        bytes.as_ref()
    };
    serde_json::from_slice(payload).map_err(|e| {
        HttpCallError::Other(AccountError::new(
            "decode_error",
            format!("invalid server JSON: {e}"),
        ))
    })
}

#[derive(Clone)]
struct PendingTicket {
    ticket_id: String,
    poll_secret: String,
}

struct WebSessionInner {
    token: Option<String>,
    user: Option<AccountUser>,
    pending_ticket: Option<PendingTicket>,
    last_used: Instant,
}

pub struct WebSession {
    auth_tx: watch::Sender<Option<String>>,
    inner: Mutex<WebSessionInner>,
}

impl WebSession {
    fn new() -> Self {
        Self {
            auth_tx: watch::Sender::new(None),
            inner: Mutex::new(WebSessionInner {
                token: None,
                user: None,
                pending_ticket: None,
                last_used: Instant::now(),
            }),
        }
    }

    pub fn subscribe_token(&self) -> watch::Receiver<Option<String>> {
        self.auth_tx.subscribe()
    }

    fn touch(&self) {
        self.inner.lock().unwrap().last_used = Instant::now();
    }

    fn last_used(&self) -> Instant {
        self.inner.lock().unwrap().last_used
    }

    fn snapshot(
        &self,
        server: &str,
        advertised_api_url: Option<&str>,
        explicit_api_url: Option<&str>,
    ) -> AccountState {
        let effective = explicit_api_url.or(advertised_api_url);
        let resolved_api_url = resolve_api_url(effective, server).ok();
        let g = self.inner.lock().unwrap();
        AccountState {
            server: server.to_string(),
            api_url: effective.map(str::to_string),
            resolved_api_url,
            signed_in: g.token.is_some(),
            user: g.user.clone(),
            host_bound: None,
            pending_ticket: g.pending_ticket.is_some(),
        }
    }

    fn token(&self) -> Option<String> {
        let mut g = self.inner.lock().unwrap();
        g.last_used = Instant::now();
        g.token.clone()
    }

    fn set_auth(&self, token: String, user: AccountUser) {
        {
            let mut g = self.inner.lock().unwrap();
            g.last_used = Instant::now();
            g.token = Some(token.clone());
            g.user = Some(user);
            g.pending_ticket = None;
        }
        self.auth_tx.send_replace(Some(token));
    }

    fn clear_auth(&self, clear_ticket: bool) {
        {
            let mut g = self.inner.lock().unwrap();
            g.last_used = Instant::now();
            g.token = None;
            g.user = None;
            if clear_ticket {
                g.pending_ticket = None;
            }
        }
        self.auth_tx.send_replace(None);
    }

    fn set_pending_ticket(&self, ticket: Option<PendingTicket>) {
        let mut g = self.inner.lock().unwrap();
        g.last_used = Instant::now();
        g.pending_ticket = ticket;
    }

    fn pending_ticket(&self) -> Option<PendingTicket> {
        let mut g = self.inner.lock().unwrap();
        g.last_used = Instant::now();
        g.pending_ticket.clone()
    }
}

pub struct AccountHub {
    link: Arc<LinkConfig>,
    explicit_api_url: Option<String>,
    advertised_api_url: Mutex<Option<String>>,
    sessions: Mutex<HashMap<String, Arc<WebSession>>>,
}

impl AccountHub {
    pub fn new(link: Arc<LinkConfig>, explicit_api_url: Option<String>) -> Self {
        Self {
            link,
            explicit_api_url: normalize_api_base(explicit_api_url.as_deref()),
            advertised_api_url: Mutex::new(None),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    pub fn set_advertised_api_url(&self, api_url: Option<String>) {
        if self.explicit_api_url.is_some() {
            return;
        }
        let normalized = normalize_api_base(api_url.as_deref());
        *self.advertised_api_url.lock().unwrap() = normalized;
    }

    pub fn effective_api_url(&self) -> Option<String> {
        self.explicit_api_url
            .clone()
            .or_else(|| self.advertised_api_url.lock().unwrap().clone())
    }

    pub fn get_or_create_session(&self, sid: &str) -> Arc<WebSession> {
        let mut map = self.sessions.lock().unwrap();
        if let Some(existing) = map.get(sid) {
            existing.touch();
            return existing.clone();
        }
        if map.len() >= MAX_WEB_SESSIONS
            && let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, v)| v.last_used())
                .map(|(k, _)| k.clone())
        {
            map.remove(&oldest_key);
        }
        let created = Arc::new(WebSession::new());
        map.insert(sid.to_string(), created.clone());
        created
    }

    fn current_tls_trust(&self) -> TlsTrust {
        match &self.link.trust {
            Trust::Pinned(fp) => TlsTrust::Pinned(*fp),
            Trust::FirstUse(store) => store
                .load(&self.link.server)
                .map_or(TlsTrust::FirstUse, TlsTrust::Pinned),
        }
    }

    fn remember_fingerprint(&self, fp: [u8; 32]) {
        if let Trust::FirstUse(store) = &self.link.trust
            && store.load(&self.link.server).is_none()
        {
            store.save(&self.link.server, fp);
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn call_raw(
        &self,
        urls: &[String],
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
    ) -> Result<(u16, Bytes), HttpCallError> {
        let trust = self.current_tls_trust();
        let mut learned_fp = None;
        let res = request_raw(
            &self.link.server,
            urls,
            trust,
            &mut learned_fp,
            method,
            path,
            token,
            extra_header,
            body,
        )
        .await;
        if let Some(fp) = learned_fp {
            self.remember_fingerprint(fp);
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    async fn call_json<R: DeserializeOwned>(
        &self,
        urls: &[String],
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
    ) -> Result<R, HttpCallError> {
        let trust = self.current_tls_trust();
        let mut learned_fp = None;
        let res = request_json(
            &self.link.server,
            urls,
            trust,
            &mut learned_fp,
            method,
            path,
            token,
            extra_header,
            body,
        )
        .await;
        if let Some(fp) = learned_fp {
            self.remember_fingerprint(fp);
        }
        res
    }

    fn candidate_urls(&self) -> Result<Vec<String>, AccountError> {
        let effective = self.effective_api_url();
        candidate_api_urls(effective.as_deref(), &self.link.server)
    }

    fn state_for(&self, session: &WebSession) -> AccountState {
        let advertised = self.advertised_api_url.lock().unwrap().clone();
        session.snapshot(
            &self.link.server,
            advertised.as_deref(),
            self.explicit_api_url.as_deref(),
        )
    }
}

fn is_valid_sid(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn generate_sid() -> String {
    let bytes: [u8; 32] = rand::random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn extract_sid_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| {
            kv.trim()
                .strip_prefix(SESSION_COOKIE_NAME)?
                .strip_prefix('=')
        })
        .map(str::trim)
        .find(|v| is_valid_sid(v))
        .map(str::to_string)
}

fn build_sid_cookie(sid: &str, secure: bool) -> HeaderValue {
    let secure = if secure { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{SESSION_COOKIE_NAME}={sid}; Path=/; HttpOnly; SameSite=Strict{secure}"
    ))
    .expect("valid sid cookie")
}

pub async fn session_cookie(State(app): State<Arc<App>>, mut req: Request, next: Next) -> Response {
    let existing = extract_sid_cookie(req.headers());
    let create = existing.is_none() && matches!(*req.method(), Method::GET | Method::HEAD);
    let sid = existing.or_else(|| create.then(generate_sid));
    let mut set_cookie = None;
    if let Some(ref sid_val) = sid {
        let _ = app.account.get_or_create_session(sid_val);
        req.extensions_mut().insert(WebSid(sid_val.clone()));
        if create {
            let secure = req.extensions().get::<Conn>().is_some_and(|c| c.tls);
            set_cookie = Some(build_sid_cookie(sid_val, secure));
        }
    }
    let mut res = next.run(req).await;
    if let Some(cookie) = set_cookie {
        res.headers_mut().append(SET_COOKIE, cookie);
    }
    res
}

fn verify_mutation_csrf(headers: &HeaderMap) -> Result<(), ApiRejection> {
    if !console::same_origin(headers) {
        return Err(ApiRejection {
            status: StatusCode::FORBIDDEN,
            err: AccountError::new("forbidden", "cross-origin request rejected"),
        });
    }
    let has_header = headers
        .get("x-airhand-web")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        == Some("1");
    if !has_header {
        return Err(ApiRejection {
            status: StatusCode::FORBIDDEN,
            err: AccountError::new("forbidden", "missing X-Airhand-Web header"),
        });
    }
    Ok(())
}

fn require_session(app: &App, req_sid: Option<&WebSid>) -> Result<Arc<WebSession>, ApiRejection> {
    let sid = req_sid
        .map(|s| s.0.as_str())
        .filter(|s| is_valid_sid(s))
        .ok_or_else(|| ApiRejection {
            status: StatusCode::BAD_REQUEST,
            err: AccountError::new("missing_session", "missing web console session cookie"),
        })?;
    Ok(app.account.get_or_create_session(sid))
}

fn require_auth(
    app: &App,
    req_sid: Option<&WebSid>,
) -> Result<(Arc<WebSession>, String, Vec<String>), ApiRejection> {
    let session = require_session(app, req_sid)?;
    let token = session
        .token()
        .ok_or_else(|| AccountError::new("unauthorized", "not signed in"))?;
    let urls = app.account.candidate_urls()?;
    Ok((session, token, urls))
}

fn validate_path_segment(id: &str) -> Result<&str, ApiRejection> {
    check_path_segment(id).map_err(ApiRejection::from)
}

#[derive(Deserialize)]
struct StateQuery {
    #[serde(default)]
    refresh: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginPayload {
    username: String,
    password: String,
    #[serde(default)]
    lang: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisterPayload {
    username: String,
    password: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    invite_code: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_code: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendEmailCodePayload {
    purpose: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    challenge_token: Option<String>,
    #[serde(default)]
    lang: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerifyLoginEmailPayload {
    challenge_token: String,
    code: String,
    #[serde(default)]
    email: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfirmPasswordResetPayload {
    email: String,
    code: String,
    new_password: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetupPayload {
    username: String,
    password: String,
    #[serde(default)]
    display_name: Option<String>,
}

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/state", get(get_state))
        .route("/server-info", get(get_server_info))
        .route("/login", post(post_login))
        .route("/login/verify", post(post_verify_login_email))
        .route("/register", post(post_register))
        .route("/email/send-code", post(post_send_email_code))
        .route("/password-reset/confirm", post(post_confirm_password_reset))
        .route("/setup", post(post_setup))
        .route("/browser-login/start", post(post_browser_start))
        .route("/browser-login/poll", post(post_browser_poll))
        .route("/browser-login/cancel", post(post_browser_cancel))
        .route("/logout", post(post_logout))
        .route("/devices", get(get_devices))
        .route(
            "/devices/owned/{id}",
            patch(patch_owned).delete(delete_owned),
        )
        .route("/devices/saved", post(post_saved))
        .route(
            "/devices/saved/{id}",
            patch(patch_saved).delete(delete_saved),
        )
        .route("/devices/groups", post(post_group))
        .route(
            "/devices/groups/{id}",
            patch(patch_group).delete(delete_group),
        )
}

async fn get_state(
    State(app): State<Arc<App>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Query(q): Query<StateQuery>,
) -> Result<Json<AccountState>, ApiRejection> {
    let session = require_session(&app, req_sid.as_ref().map(|e| &e.0))?;
    let wants_refresh = q
        .refresh
        .as_deref()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if wants_refresh && let Some(token) = session.token() {
        let urls = app.account.candidate_urls()?;
        match app
            .account
            .call_json::<MeResponse>(&urls, Method::GET, "/api/auth/me", Some(&token), None, None)
            .await
        {
            Ok(me) => session.set_auth(token, me.user),
            Err(HttpCallError::Status {
                status: 401 | 403, ..
            }) => session.clear_auth(false),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(Json(app.account.state_for(&session)))
}

async fn get_server_info(
    State(app): State<Arc<App>>,
) -> Result<Json<ServerAuthInfo>, ApiRejection> {
    let urls = app.account.candidate_urls()?;
    let info: ServerAuthInfo = app
        .account
        .call_json(&urls, Method::GET, "/api/health", None, None, None)
        .await?;
    if let Some(public_url) = info.public_api_url.clone() {
        app.account.set_advertised_api_url(Some(public_url));
    }
    Ok(Json(info))
}

fn put_nonempty(body: &mut serde_json::Value, fields: &[(&str, Option<&str>)]) {
    if let Some(obj) = body.as_object_mut() {
        for &(k, v) in fields {
            if let Some(s) = v.map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert(k.into(), serde_json::Value::String(s.to_string()));
            }
        }
    }
}

fn resolve_or_create_session(app: &App, req_sid: Option<&WebSid>) -> (Arc<WebSession>, Option<String>) {
    match req_sid {
        Some(sid) if is_valid_sid(&sid.0) => (app.account.get_or_create_session(&sid.0), None),
        _ => {
            let sid = generate_sid();
            (app.account.get_or_create_session(&sid), Some(sid))
        }
    }
}

fn auth_session_response(
    app: &App,
    session: &WebSession,
    new_cookie: Option<String>,
    req_conn: Option<&Conn>,
) -> Response {
    let mut res = Json(app.account.state_for(session)).into_response();
    if let Some(sid) = new_cookie {
        let secure = req_conn.is_some_and(|c| c.tls);
        res.headers_mut()
            .append(SET_COOKIE, build_sid_cookie(&sid, secure));
    }
    res
}

async fn post_public<R: DeserializeOwned>(
    app: &App,
    path: &str,
    body: &serde_json::Value,
) -> Result<R, ApiRejection> {
    let urls = app.account.candidate_urls()?;
    app.account
        .call_json(&urls, Method::POST, path, None, None, Some(body))
        .await
        .map_err(ApiRejection::from)
}

async fn authed_json<R: DeserializeOwned>(
    app: &App,
    headers: Option<&HeaderMap>,
    req_sid: Option<&WebSid>,
    method: Method,
    path: &str,
    body: Option<&serde_json::Value>,
) -> Result<R, ApiRejection> {
    if let Some(h) = headers {
        verify_mutation_csrf(h)?;
    }
    let (_session, token, urls) = require_auth(app, req_sid)?;
    app.account
        .call_json(&urls, method, path, Some(&token), None, body)
        .await
        .map_err(ApiRejection::from)
}

async fn authed_delete_id(
    app: &App,
    headers: &HeaderMap,
    req_sid: Option<&WebSid>,
    prefix: &str,
    id: &str,
) -> Result<StatusCode, ApiRejection> {
    verify_mutation_csrf(headers)?;
    let id = validate_path_segment(id)?;
    let (_session, token, urls) = require_auth(app, req_sid)?;
    let _ = app
        .account
        .call_raw(
            &urls,
            Method::DELETE,
            &format!("{prefix}{id}"),
            Some(&token),
            None,
            None,
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn forward_auth_session(
    app: &Arc<App>,
    headers: &HeaderMap,
    req_sid: Option<&WebSid>,
    req_conn: Option<&Conn>,
    upstream_path: &str,
    payload: serde_json::Value,
) -> Result<Response, ApiRejection> {
    verify_mutation_csrf(headers)?;
    let (session, new_cookie) = resolve_or_create_session(app, req_sid);
    let resp: LoginResponse = post_public(app, upstream_path, &payload).await?;
    session.set_auth(resp.session_token, resp.user);
    Ok(auth_session_response(app, &session, new_cookie, req_conn))
}

async fn post_login(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    req_conn: Option<axum::Extension<Conn>>,
    Json(body): Json<LoginPayload>,
) -> Result<Response, ApiRejection> {
    verify_mutation_csrf(&headers)?;
    let mut payload = serde_json::json!({
        "username": body.username.trim(),
        "password": body.password,
        "clientType": "web",
        "clientName": app.link.name,
    });
    put_nonempty(&mut payload, &[("lang", body.lang.as_deref())]);
    let raw: serde_json::Value = post_public(&app, "/api/auth/login", &payload).await?;
    if raw
        .get("requiresEmailVerification")
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        let challenge: LoginChallenge = serde_json::from_value(raw).map_err(|e| {
            AccountError::new("decode_error", format!("invalid server JSON: {e}"))
        })?;
        return Ok(Json(challenge).into_response());
    }
    let resp: LoginResponse = serde_json::from_value(raw)
        .map_err(|e| AccountError::new("decode_error", format!("invalid server JSON: {e}")))?;
    let (session, new_cookie) = resolve_or_create_session(&app, req_sid.as_ref().map(|e| &e.0));
    session.set_auth(resp.session_token, resp.user);
    Ok(auth_session_response(
        &app,
        &session,
        new_cookie,
        req_conn.as_ref().map(|e| &e.0),
    ))
}

async fn post_verify_login_email(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    req_conn: Option<axum::Extension<Conn>>,
    Json(body): Json<VerifyLoginEmailPayload>,
) -> Result<Response, ApiRejection> {
    let mut payload = serde_json::json!({
        "challengeToken": body.challenge_token.trim(),
        "code": body.code.trim(),
    });
    put_nonempty(&mut payload, &[("email", body.email.as_deref())]);
    forward_auth_session(
        &app,
        &headers,
        req_sid.as_ref().map(|e| &e.0),
        req_conn.as_ref().map(|e| &e.0),
        "/api/auth/login/verify",
        payload,
    )
    .await
}

async fn post_send_email_code(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<SendEmailCodePayload>,
) -> Result<Json<serde_json::Value>, ApiRejection> {
    verify_mutation_csrf(&headers)?;
    let mut payload = serde_json::json!({ "purpose": body.purpose.trim() });
    put_nonempty(
        &mut payload,
        &[
            ("email", body.email.as_deref()),
            ("challengeToken", body.challenge_token.as_deref()),
            ("lang", body.lang.as_deref()),
        ],
    );
    Ok(Json(
        post_public(&app, "/api/auth/email/send-code", &payload).await?,
    ))
}

async fn post_confirm_password_reset(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<ConfirmPasswordResetPayload>,
) -> Result<Json<serde_json::Value>, ApiRejection> {
    verify_mutation_csrf(&headers)?;
    let payload = serde_json::json!({
        "email": body.email.trim(),
        "code": body.code.trim(),
        "newPassword": body.new_password,
    });
    Ok(Json(
        post_public(&app, "/api/auth/password-reset/confirm", &payload).await?,
    ))
}

async fn post_register(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    req_conn: Option<axum::Extension<Conn>>,
    Json(body): Json<RegisterPayload>,
) -> Result<Response, ApiRejection> {
    let mut payload = serde_json::json!({
        "username": body.username.trim(),
        "password": body.password,
        "clientType": "web",
        "clientName": app.link.name,
    });
    put_nonempty(
        &mut payload,
        &[
            ("displayName", body.display_name.as_deref()),
            ("inviteCode", body.invite_code.as_deref()),
            ("email", body.email.as_deref()),
            ("emailCode", body.email_code.as_deref()),
        ],
    );
    forward_auth_session(
        &app,
        &headers,
        req_sid.as_ref().map(|e| &e.0),
        req_conn.as_ref().map(|e| &e.0),
        "/api/auth/register",
        payload,
    )
    .await
}

async fn post_setup(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    req_conn: Option<axum::Extension<Conn>>,
    Json(body): Json<SetupPayload>,
) -> Result<Response, ApiRejection> {
    let mut payload = serde_json::json!({
        "username": body.username.trim(),
        "password": body.password,
    });
    put_nonempty(&mut payload, &[("displayName", body.display_name.as_deref())]);
    forward_auth_session(
        &app,
        &headers,
        req_sid.as_ref().map(|e| &e.0),
        req_conn.as_ref().map(|e| &e.0),
        "/api/setup",
        payload,
    )
    .await
}

async fn post_browser_start(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
) -> Result<Json<BrowserLoginStart>, ApiRejection> {
    verify_mutation_csrf(&headers)?;
    let session = require_session(&app, req_sid.as_ref().map(|e| &e.0))?;
    let payload = serde_json::json!({ "clientName": app.link.name });
    let ticket: TicketResponse = post_public(&app, "/api/auth/ticket", &payload).await?;
    let effective = app.account.effective_api_url();
    let base = resolve_api_url(effective.as_deref(), &app.link.server)?;
    let login_url = format!("{base}/manage/login?ticketId={}", ticket.ticket_id);
    session.set_pending_ticket(Some(PendingTicket {
        ticket_id: ticket.ticket_id.clone(),
        poll_secret: ticket.poll_secret,
    }));
    Ok(Json(BrowserLoginStart {
        ticket_id: ticket.ticket_id,
        expires_in_secs: ticket.expires_in_secs,
        login_url,
    }))
}

async fn post_browser_poll(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
) -> Result<Json<BrowserLoginPoll>, ApiRejection> {
    verify_mutation_csrf(&headers)?;
    let session = require_session(&app, req_sid.as_ref().map(|e| &e.0))?;
    let ticket = session
        .pending_ticket()
        .ok_or_else(|| AccountError::new("no_pending_ticket", "no pending browser login"))?;
    let tid = validate_path_segment(&ticket.ticket_id)?;
    let urls = app.account.candidate_urls()?;
    let path = format!("/api/auth/ticket/{tid}");
    match app
        .account
        .call_json::<PollTicketResponse>(
            &urls,
            Method::GET,
            &path,
            None,
            Some(("x-poll-secret", &ticket.poll_secret)),
            None,
        )
        .await
    {
        Ok(resp) => {
            if resp.status == "approved" {
                let (Some(token), Some(user)) = (resp.token, resp.user) else {
                    session.set_pending_ticket(None);
                    return Err(AccountError::new(
                        "decode_error",
                        "approved ticket response missing token or user",
                    )
                    .into());
                };
                session.set_auth(token, user);
                return Ok(Json(BrowserLoginPoll {
                    status: "approved".into(),
                    state: Some(app.account.state_for(&session)),
                }));
            }
            if resp.status == "expired" {
                session.set_pending_ticket(None);
            }
            Ok(Json(BrowserLoginPoll {
                status: resp.status,
                state: None,
            }))
        }
        Err(HttpCallError::Status { status: 404, err }) => {
            session.set_pending_ticket(None);
            Err(ApiRejection {
                status: StatusCode::NOT_FOUND,
                err,
            })
        }
        Err(e) => Err(e.into()),
    }
}

async fn post_browser_cancel(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
) -> Result<StatusCode, ApiRejection> {
    verify_mutation_csrf(&headers)?;
    let session = require_session(&app, req_sid.as_ref().map(|e| &e.0))?;
    session.set_pending_ticket(None);
    Ok(StatusCode::NO_CONTENT)
}

async fn post_logout(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
) -> Result<Json<AccountState>, ApiRejection> {
    verify_mutation_csrf(&headers)?;
    let session = require_session(&app, req_sid.as_ref().map(|e| &e.0))?;
    if let (Some(tok), Ok(urls)) = (session.token(), app.account.candidate_urls()) {
        let _ = app
            .account
            .call_raw(&urls, Method::POST, "/api/auth/logout", Some(&tok), None, None)
            .await;
    }
    session.clear_auth(true);
    Ok(Json(app.account.state_for(&session)))
}

async fn get_devices(
    State(app): State<Arc<App>>,
    req_sid: Option<axum::Extension<WebSid>>,
) -> Result<Json<CloudDevicesSnapshot>, ApiRejection> {
    Ok(Json(
        authed_json(
            &app,
            None,
            req_sid.as_ref().map(|e| &e.0),
            Method::GET,
            "/api/devices",
            None,
        )
        .await?,
    ))
}

async fn patch_owned(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<OwnedDevice>, ApiRejection> {
    let id = validate_path_segment(&id)?;
    let res: DeviceWrapper = authed_json(
        &app,
        Some(&headers),
        req_sid.as_ref().map(|e| &e.0),
        Method::PATCH,
        &format!("/api/devices/owned/{id}"),
        Some(&body),
    )
    .await?;
    Ok(Json(res.device))
}

async fn delete_owned(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiRejection> {
    authed_delete_id(
        &app,
        &headers,
        req_sid.as_ref().map(|e| &e.0),
        "/api/devices/owned/",
        &id,
    )
    .await
}

async fn post_saved(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<SavedDevice>, ApiRejection> {
    let res: SavedWrapper = authed_json(
        &app,
        Some(&headers),
        req_sid.as_ref().map(|e| &e.0),
        Method::POST,
        "/api/devices/saved",
        Some(&body),
    )
    .await?;
    Ok(Json(res.device))
}

async fn patch_saved(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<SavedDevice>, ApiRejection> {
    let id = validate_path_segment(&id)?;
    let res: SavedWrapper = authed_json(
        &app,
        Some(&headers),
        req_sid.as_ref().map(|e| &e.0),
        Method::PATCH,
        &format!("/api/devices/saved/{id}"),
        Some(&body),
    )
    .await?;
    Ok(Json(res.device))
}

async fn delete_saved(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiRejection> {
    authed_delete_id(
        &app,
        &headers,
        req_sid.as_ref().map(|e| &e.0),
        "/api/devices/saved/",
        &id,
    )
    .await
}

async fn post_group(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<DeviceGroup>, ApiRejection> {
    let res: GroupWrapper = authed_json(
        &app,
        Some(&headers),
        req_sid.as_ref().map(|e| &e.0),
        Method::POST,
        "/api/devices/groups",
        Some(&body),
    )
    .await?;
    Ok(Json(res.group))
}

async fn patch_group(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<DeviceGroup>, ApiRejection> {
    let id = validate_path_segment(&id)?;
    let res: GroupWrapper = authed_json(
        &app,
        Some(&headers),
        req_sid.as_ref().map(|e| &e.0),
        Method::PATCH,
        &format!("/api/devices/groups/{id}"),
        Some(&body),
    )
    .await?;
    Ok(Json(res.group))
}

async fn delete_group(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiRejection> {
    authed_delete_id(
        &app,
        &headers,
        req_sid.as_ref().map(|e| &e.0),
        "/api/devices/groups/",
        &id,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_link::account::PinnedVerifier;
    use axum::http::HeaderValue;
    use rustls::client::danger::ServerCertVerifier;
    use rustls::pki_types::{CertificateDer, UnixTime};
    use sha2::{Digest, Sha256};
    use tokio::net::TcpListener;
    use tower::ServiceExt;

    #[test]
    fn resolve_api_url_prefers_explicit_and_builds_loopback_fallback() {
        assert_eq!(
            resolve_api_url(Some("https://api.example.com/"), "relay.example.com:4433").unwrap(),
            "https://api.example.com"
        );
        assert_eq!(
            resolve_api_url(None, "relay.example.com:4433").unwrap(),
            "https://relay.example.com:8091"
        );
        assert_eq!(
            resolve_api_url(None, "[::1]:4433").unwrap(),
            "https://[::1]:8091"
        );
        assert_eq!(
            candidate_api_urls(None, "127.0.0.1:4433").unwrap(),
            vec![
                "https://127.0.0.1:8091".to_string(),
                "http://127.0.0.1:8091".to_string()
            ]
        );
    }

    #[test]
    fn pinned_verifier_accepts_matching_sha256_and_rejects_mismatch() {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let der = CertificateDer::from(cert.cert.der().to_vec());
        let expected: [u8; 32] = Sha256::digest(der.as_ref()).into();
        let verifier = PinnedVerifier::new(expected);
        let name = ServerName::try_from("localhost").unwrap();
        assert!(
            verifier
                .verify_server_cert(&der, &[], &name, &[], UnixTime::now())
                .is_ok()
        );
        let wrong = PinnedVerifier::new([0u8; 32]);
        assert!(
            wrong
                .verify_server_cert(&der, &[], &name, &[], UnixTime::now())
                .is_err()
        );
    }

    #[test]
    fn session_cookie_parsing_and_watch_channel_updates() {
        let link = Arc::new(LinkConfig::new("127.0.0.1:4433", "", "Web", "linux").unwrap());
        let hub = AccountHub::new(link, None);
        let sid = "a".repeat(64);
        let sess = hub.get_or_create_session(&sid);
        let rx = sess.subscribe_token();
        assert_eq!(*rx.borrow(), None);

        sess.set_auth(
            "ahs_secret".into(),
            AccountUser {
                id: "u1".into(),
                username: "alice".into(),
                display_name: "Alice".into(),
                email: String::new(),
                email_verified: false,
                role: "user".into(),
            },
        );
        assert_eq!(rx.borrow().as_deref(), Some("ahs_secret"));

        let mut headers = HeaderMap::new();
        headers.insert(
            COOKIE,
            HeaderValue::from_str(&format!("foo=bar; {SESSION_COOKIE_NAME}={sid}; x=1")).unwrap(),
        );
        assert_eq!(extract_sid_cookie(&headers).as_deref(), Some(sid.as_str()));

        sess.clear_auth(true);
        assert_eq!(*rx.borrow(), None);
    }

    #[tokio::test]
    async fn web_account_proxy_roundtrip_and_csrf_guard() {
        let upstream = Router::new()
            .route(
                "/api/auth/login",
                post(|| async {
                    Json(serde_json::json!({
                        "user": {
                            "id": "u1",
                            "username": "alice",
                            "displayName": "Alice",
                            "email": "alice@example.com",
                            "role": "user"
                        },
                        "sessionToken": "ahs_test_123"
                    }))
                }),
            )
            .route(
                "/api/devices",
                get(|headers: HeaderMap| async move {
                    let auth = headers
                        .get(AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    if auth != "Bearer ahs_test_123" {
                        return (
                            StatusCode::UNAUTHORIZED,
                            Json(serde_json::json!({"error":"unauthorized","message":"bad token"})),
                        )
                            .into_response();
                    }
                    Json(serde_json::json!({
                        "ownedDevices": [],
                        "savedDevices": [],
                        "groups": [{ "id": "g1", "name": "Home", "sortOrder": 0, "createdAt": 1 }]
                    }))
                    .into_response()
                }),
            )
            .route(
                "/api/auth/logout",
                post(|| async { StatusCode::NO_CONTENT }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, upstream).await;
        });

        let link = Arc::new(LinkConfig::new("127.0.0.1:4433", "", "Airhand Web", "linux").unwrap());
        let hub = Arc::new(AccountHub::new(
            link.clone(),
            Some(format!("http://{addr}")),
        ));
        let app = Arc::new(App {
            link,
            auth: None,
            identity: airhand_link::secure::Identity::generate(),
            account: hub,
        });
        let tmp = std::env::temp_dir().join(format!("airhand-web-acct-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let router = crate::http::router(app.clone(), &tmp);

        let res = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/account/state")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let set_cookie = res
            .headers()
            .get(SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let cookie_pair = set_cookie.split(';').next().unwrap().to_string();
        let sid = cookie_pair
            .strip_prefix(&format!("{SESSION_COOKIE_NAME}="))
            .unwrap()
            .to_string();
        let rx = app.account.get_or_create_session(&sid).subscribe_token();

        let bad_login = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method(Method::POST)
                    .uri("/api/account/login")
                    .header(COOKIE, &cookie_pair)
                    .header(CONTENT_TYPE, "application/json")
                    .body(axum::body::Body::from(
                        r#"{"username":"alice","password":"secret"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_login.status(), StatusCode::FORBIDDEN);

        let ok_login = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method(Method::POST)
                    .uri("/api/account/login")
                    .header(COOKIE, &cookie_pair)
                    .header(CONTENT_TYPE, "application/json")
                    .header("x-airhand-web", "1")
                    .body(axum::body::Body::from(
                        r#"{"username":"alice","password":"secret"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_login.status(), StatusCode::OK);
        assert_eq!(rx.borrow().as_deref(), Some("ahs_test_123"));

        let devs = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/account/devices")
                    .header(COOKIE, &cookie_pair)
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(devs.status(), StatusCode::OK);
        let body_bytes = devs.into_body().collect().await.unwrap().to_bytes();
        let snap: CloudDevicesSnapshot = serde_json::from_slice(&body_bytes).unwrap();
        assert_eq!(snap.groups.len(), 1);
        assert_eq!(snap.groups[0].name, "Home");

        let logout = router
            .oneshot(
                axum::http::Request::builder()
                    .method(Method::POST)
                    .uri("/api/account/logout")
                    .header(COOKIE, &cookie_pair)
                    .header("x-airhand-web", "1")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(logout.status(), StatusCode::OK);
        assert_eq!(*rx.borrow(), None);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn web_account_register_and_setup_proxy() {
        let upstream = Router::new()
            .route(
                "/api/auth/register",
                post(|Json(body): Json<serde_json::Value>| async move {
                    assert_eq!(body["username"], "newuser");
                    assert_eq!(body["inviteCode"], "INV-99");
                    (
                        StatusCode::CREATED,
                        Json(serde_json::json!({
                            "user": {
                                "id": "u2",
                                "username": "newuser",
                                "displayName": "New User",
                                "email": "",
                                "role": "user"
                            },
                            "sessionToken": "ahs_reg_456"
                        })),
                    )
                }),
            )
            .route(
                "/api/setup",
                post(|Json(body): Json<serde_json::Value>| async move {
                    assert_eq!(body["username"], "admin");
                    (
                        StatusCode::CREATED,
                        Json(serde_json::json!({
                            "user": {
                                "id": "u0",
                                "username": "admin",
                                "displayName": "Admin",
                                "email": "",
                                "role": "admin"
                            },
                            "sessionToken": "ahs_setup_789"
                        })),
                    )
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, upstream).await;
        });

        let link = Arc::new(LinkConfig::new("127.0.0.1:4433", "", "Airhand Web", "linux").unwrap());
        let hub = Arc::new(AccountHub::new(
            link.clone(),
            Some(format!("http://{addr}")),
        ));
        let app = Arc::new(App {
            link,
            auth: None,
            identity: airhand_link::secure::Identity::generate(),
            account: hub,
        });
        let tmp = std::env::temp_dir().join(format!("airhand-web-reg-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let router = crate::http::router(app.clone(), &tmp);

        let bad_reg = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method(Method::POST)
                    .uri("/api/account/register")
                    .header(CONTENT_TYPE, "application/json")
                    .body(axum::body::Body::from(
                        r#"{"username":"newuser","password":"password123","inviteCode":"INV-99"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_reg.status(), StatusCode::FORBIDDEN);

        let ok_reg = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method(Method::POST)
                    .uri("/api/account/register")
                    .header(CONTENT_TYPE, "application/json")
                    .header("x-airhand-web", "1")
                    .body(axum::body::Body::from(
                        r#"{"username":"newuser","password":"password123","displayName":"New User","inviteCode":"INV-99"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_reg.status(), StatusCode::OK);
        let set_cookie = ok_reg
            .headers()
            .get(SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let sid = set_cookie
            .split(';')
            .next()
            .unwrap()
            .strip_prefix(&format!("{SESSION_COOKIE_NAME}="))
            .unwrap()
            .to_string();
        let rx = app.account.get_or_create_session(&sid).subscribe_token();
        assert_eq!(rx.borrow().as_deref(), Some("ahs_reg_456"));

        let cookie_pair = format!("{SESSION_COOKIE_NAME}={sid}");
        let ok_setup = router
            .oneshot(
                axum::http::Request::builder()
                    .method(Method::POST)
                    .uri("/api/account/setup")
                    .header(COOKIE, &cookie_pair)
                    .header(CONTENT_TYPE, "application/json")
                    .header("x-airhand-web", "1")
                    .body(axum::body::Body::from(
                        r#"{"username":"admin","password":"password123","displayName":"Admin"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_setup.status(), StatusCode::OK);
        assert_eq!(rx.borrow().as_deref(), Some("ahs_setup_789"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn web_account_email_challenge_reset_and_register_proxy() {
        let upstream = Router::new()
            .route(
                "/api/health",
                get(|| async {
                    Json(serde_json::json!({
                        "needsSetup": false,
                        "registrationMode": "open",
                        "guestRelayKbps": 1000,
                        "email": {
                            "configured": true,
                            "verifyOnRegister": true,
                            "verifyOnLogin": true,
                            "passwordResetEnabled": true
                        }
                    }))
                }),
            )
            .route(
                "/api/auth/email/send-code",
                post(|Json(body): Json<serde_json::Value>| async move {
                    assert_eq!(body["purpose"], "register");
                    assert_eq!(body["email"], "bob@example.com");
                    assert_eq!(body["lang"], "zh");
                    Json(serde_json::json!({
                        "ok": true,
                        "expiresInSecs": 600,
                        "cooldownSecs": 60
                    }))
                }),
            )
            .route(
                "/api/auth/register",
                post(|Json(body): Json<serde_json::Value>| async move {
                    assert_eq!(body["email"], "bob@example.com");
                    assert_eq!(body["emailCode"], "123456");
                    Json(serde_json::json!({
                        "user": {
                            "id": "u_bob",
                            "username": "bob",
                            "displayName": "Bob",
                            "email": "bob@example.com",
                            "emailVerified": true,
                            "role": "user"
                        },
                        "sessionToken": "ahs_reg_email"
                    }))
                }),
            )
            .route(
                "/api/auth/login",
                post(|Json(body): Json<serde_json::Value>| async move {
                    assert_eq!(body["lang"], "en");
                    Json(serde_json::json!({
                        "requiresEmailVerification": true,
                        "challengeToken": "chal_abc",
                        "maskedEmail": "b***@example.com",
                        "needsEmailBinding": false,
                        "expiresInSecs": 600,
                        "cooldownSecs": 60
                    }))
                }),
            )
            .route(
                "/api/auth/login/verify",
                post(|Json(body): Json<serde_json::Value>| async move {
                    assert_eq!(body["challengeToken"], "chal_abc");
                    assert_eq!(body["code"], "654321");
                    Json(serde_json::json!({
                        "user": {
                            "id": "u_bob",
                            "username": "bob",
                            "displayName": "Bob",
                            "email": "bob@example.com",
                            "emailVerified": true,
                            "role": "user"
                        },
                        "sessionToken": "ahs_login_email"
                    }))
                }),
            )
            .route(
                "/api/auth/password-reset/confirm",
                post(|Json(body): Json<serde_json::Value>| async move {
                    assert_eq!(body["email"], "bob@example.com");
                    assert_eq!(body["code"], "111222");
                    assert_eq!(body["newPassword"], "newpass1234");
                    Json(serde_json::json!({ "ok": true }))
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, upstream).await;
        });

        let link = Arc::new(LinkConfig::new("127.0.0.1:4433", "", "Airhand Web", "linux").unwrap());
        let hub = Arc::new(AccountHub::new(
            link.clone(),
            Some(format!("http://{addr}")),
        ));
        let app = Arc::new(App {
            link,
            auth: None,
            identity: airhand_link::secure::Identity::generate(),
            account: hub,
        });
        let tmp = std::env::temp_dir().join(format!("airhand-web-email-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let router = crate::http::router(app.clone(), &tmp);

        let info_res = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method(Method::GET)
                    .uri("/api/account/server-info")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(info_res.status(), StatusCode::OK);
        let info_body = axum::body::to_bytes(info_res.into_body(), 16384).await.unwrap();
        let info_json: serde_json::Value = serde_json::from_slice(&info_body).unwrap();
        assert_eq!(info_json["email"]["configured"], true);
        assert_eq!(info_json["email"]["verifyOnRegister"], true);
        assert_eq!(info_json["email"]["verifyOnLogin"], true);
        assert_eq!(info_json["email"]["passwordResetEnabled"], true);

        let send_res = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method(Method::POST)
                    .uri("/api/account/email/send-code")
                    .header(CONTENT_TYPE, "application/json")
                    .header("x-airhand-web", "1")
                    .body(axum::body::Body::from(
                        r#"{"purpose":"register","email":"bob@example.com","lang":"zh"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(send_res.status(), StatusCode::OK);

        let reg_res = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method(Method::POST)
                    .uri("/api/account/register")
                    .header(CONTENT_TYPE, "application/json")
                    .header("x-airhand-web", "1")
                    .body(axum::body::Body::from(
                        r#"{"username":"bob","password":"password123","email":"bob@example.com","emailCode":"123456"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reg_res.status(), StatusCode::OK);

        let chal_res = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method(Method::POST)
                    .uri("/api/account/login")
                    .header(CONTENT_TYPE, "application/json")
                    .header("x-airhand-web", "1")
                    .body(axum::body::Body::from(
                        r#"{"username":"bob","password":"password123","lang":"en"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(chal_res.status(), StatusCode::OK);
        assert!(chal_res.headers().get(SET_COOKIE).is_none());
        let chal_body = axum::body::to_bytes(chal_res.into_body(), 16384).await.unwrap();
        let chal_json: serde_json::Value = serde_json::from_slice(&chal_body).unwrap();
        assert_eq!(chal_json["requiresEmailVerification"], true);
        assert_eq!(chal_json["challengeToken"], "chal_abc");

        let ver_res = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method(Method::POST)
                    .uri("/api/account/login/verify")
                    .header(CONTENT_TYPE, "application/json")
                    .header("x-airhand-web", "1")
                    .body(axum::body::Body::from(
                        r#"{"challengeToken":"chal_abc","code":"654321"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ver_res.status(), StatusCode::OK);
        let set_cookie = ver_res
            .headers()
            .get(SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let sid = set_cookie
            .split(';')
            .next()
            .unwrap()
            .strip_prefix(&format!("{SESSION_COOKIE_NAME}="))
            .unwrap()
            .to_string();
        let rx = app.account.get_or_create_session(&sid).subscribe_token();
        assert_eq!(rx.borrow().as_deref(), Some("ahs_login_email"));

        let reset_res = router
            .oneshot(
                axum::http::Request::builder()
                    .method(Method::POST)
                    .uri("/api/account/password-reset/confirm")
                    .header(CONTENT_TYPE, "application/json")
                    .header("x-airhand-web", "1")
                    .body(axum::body::Body::from(
                        r#"{"email":"bob@example.com","code":"111222","newPassword":"newpass1234"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reset_res.status(), StatusCode::OK);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn self_signed_https_pinned_mismatch_and_tofu_flows() {
        use airhand_link::net::{MemoryTrust, TrustStore, format_fingerprint};
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio_rustls::TlsAcceptor;

        let _ = rustls::crypto::ring::default_provider().install_default();
        let ck = rcgen::generate_simple_self_signed(vec!["airhand".into(), "localhost".into()])
            .unwrap();
        let der = CertificateDer::from(ck.cert.der().to_vec());
        let fp: [u8; 32] = Sha256::digest(der.as_ref()).into();
        let fp_hex = format_fingerprint(&fp);
        let key = PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der()).into();
        let srv_cfg = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![der], key)
            .unwrap(),
        );
        let acceptor = TlsAcceptor::from(srv_cfg);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv_task = tokio::spawn(async move {
            loop {
                let Ok((sock, _)) = listener.accept().await else {
                    break;
                };
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(sock).await else {
                        return;
                    };
                    let mut buf = [0u8; 2048];
                    if tls.read(&mut buf).await.is_err() {
                        return;
                    }
                    let payload = serde_json::json!({
                        "needsSetup": false,
                        "registrationMode": "admin_only",
                        "guestRelayKbps": 1000,
                        "publicApiUrl": null,
                        "oauth": { "google": false, "github": false, "wechat": false }
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = tls.write_all(resp.as_bytes()).await;
                    let _ = tls.shutdown().await;
                });
            }
        });

        let api_url = format!("https://{addr}");
        let urls = vec![api_url.clone()];

        // 1. Pinned fingerprint matches -> succeeds
        let link_ok =
            Arc::new(LinkConfig::new("127.0.0.1:4433", &fp_hex, "Web", "linux").unwrap());
        let hub_ok = AccountHub::new(link_ok, Some(api_url.clone()));
        let info: ServerAuthInfo = hub_ok
            .call_json(&urls, Method::GET, "/api/health", None, None, None)
            .await
            .map_err(|e| match e {
                HttpCallError::Other(err) | HttpCallError::Status { err, .. } => err,
            })
            .unwrap();
        assert_eq!(info.registration_mode, "admin_only");

        // 2. Pinned fingerprint mismatches -> tls_error
        let wrong_hex = "00".repeat(32);
        let link_bad =
            Arc::new(LinkConfig::new("127.0.0.1:4433", &wrong_hex, "Web", "linux").unwrap());
        let hub_bad = AccountHub::new(link_bad, Some(api_url.clone()));
        let err = hub_bad
            .call_json::<ServerAuthInfo>(&urls, Method::GET, "/api/health", None, None, None)
            .await
            .unwrap_err();
        match err {
            HttpCallError::Other(ae) => assert_eq!(ae.code, "tls_error"),
            HttpCallError::Status { err, .. } => panic!("unexpected status err: {err}"),
        }

        // 3. FirstUse on same host -> succeeds and persists fp into TrustStore
        let store1 = Arc::new(MemoryTrust::default());
        let link_tofu = Arc::new(
            LinkConfig::new("127.0.0.1:4433", "", "Web", "linux")
                .unwrap()
                .with_store(store1.clone()),
        );
        let hub_tofu = AccountHub::new(link_tofu, Some(api_url.clone()));
        let info2: ServerAuthInfo = hub_tofu
            .call_json(&urls, Method::GET, "/api/health", None, None, None)
            .await
            .map_err(|e| match e {
                HttpCallError::Other(err) | HttpCallError::Status { err, .. } => err,
            })
            .unwrap();
        assert_eq!(info2.registration_mode, "admin_only");
        assert_eq!(store1.load("127.0.0.1:4433"), Some(fp));

        // 4. FirstUse on different host -> tls_error and nothing persisted
        let store2 = Arc::new(MemoryTrust::default());
        let link_cross = Arc::new(
            LinkConfig::new("other.example.com:4433", "", "Web", "linux")
                .unwrap()
                .with_store(store2.clone()),
        );
        let hub_cross = AccountHub::new(link_cross, Some(api_url));
        let err2 = hub_cross
            .call_json::<ServerAuthInfo>(&urls, Method::GET, "/api/health", None, None, None)
            .await
            .unwrap_err();
        match err2 {
            HttpCallError::Other(ae) => assert_eq!(ae.code, "tls_error"),
            HttpCallError::Status { err, .. } => panic!("unexpected status err: {err}"),
        }
        assert_eq!(store2.load("other.example.com:4433"), None);

        srv_task.abort();
    }
}
