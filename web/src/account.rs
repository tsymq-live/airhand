use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use airhand_link::LinkConfig;
pub use airhand_link::account::{
    AccountError, AccountSubscription, AccountUser, DeviceGroup, LoginChallenge, ServerAuthInfo,
    TicketAttachmentData, TicketDetail, TicketListResponse, TicketReadResponse,
    TicketReplyResponse, TicketSummary, TicketUnreadSummary, resolve_api_url,
};
use airhand_link::account::{
    DeviceWrapper as SharedDeviceWrapper, GroupWrapper, HTTP_TIMEOUT, LoginResponse, MeResponse,
    PollTicketResponse, SavedWrapper as SharedSavedWrapper, ServerApiErrorBody,
    TicketDetailWrapper, TicketResponse, TicketSummaryWrapper, TlsTrust, candidate_api_urls,
    encode_query_component, error_from_status, looks_like_api_response, normalize_api_base,
    pinned_or_fallback_tls_config, tofu_tls_config, url_matches_relay_host,
    validate_path_segment as check_path_segment,
};
use airhand_link::net::Trust;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State};
use axum::http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, COOKIE, HOST, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::ServerName;
use rustls::{ALL_VERSIONS, ClientConfig, RootCertStore};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio_rustls::TlsConnector;

use crate::console;
use crate::http::{App, Conn, is_https_request};

const SESSION_COOKIE_NAME: &str = "airhand_web_sid";
const MAX_ANON_SESSIONS: usize = 1024;
const MAX_AUTH_SESSIONS: usize = 256;
const ANON_SESSION_TTL: Duration = Duration::from_secs(3600);
const AUTH_SESSION_TTL: Duration = Duration::from_secs(24 * 3600);
const MAX_UPSTREAM_BODY: usize = 4 * 1024 * 1024;
const MAX_PINNED_TLS_CACHE: usize = 64;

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

static WEBPKI_VERIFIER: LazyLock<Arc<dyn ServerCertVerifier>> = LazyLock::new(|| {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let roots = Arc::new(RootCertStore::from_iter(
        webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
    ));
    WebPkiServerVerifier::builder_with_provider(roots, provider)
        .build()
        .expect("webpki verifier") as Arc<dyn ServerCertVerifier>
});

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

static PINNED_TLS_CACHE: LazyLock<Mutex<HashMap<[u8; 32], Arc<ClientConfig>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn cached_pinned_tls_config(fp: [u8; 32]) -> Arc<ClientConfig> {
    let mut cache = PINNED_TLS_CACHE.lock().unwrap();
    if let Some(cfg) = cache.get(&fp) {
        return Arc::clone(cfg);
    }
    if cache.len() >= MAX_PINNED_TLS_CACHE
        && let Some(evict) = cache.keys().next().copied()
    {
        cache.remove(&evict);
    }
    let cfg = pinned_or_fallback_tls_config(fp, Arc::clone(&WEBPKI_VERIFIER));
    cache.insert(fp, Arc::clone(&cfg));
    cfg
}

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
            "not_found" => StatusCode::NOT_FOUND,
            "ticket_expired" | "no_pending_ticket" | "invalid_server" => StatusCode::BAD_REQUEST,
            _ => StatusCode::BAD_REQUEST,
        };
        Self { status, err }
    }
}

enum TransportAttemptErr {
    Tls(String),
    Network(String),
}

fn is_loopback_host(bare_host: &str) -> bool {
    bare_host.eq_ignore_ascii_case("localhost")
        || bare_host
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback())
}

fn is_blocked_cross_host(bare_host: &str) -> bool {
    let lower = bare_host.trim().trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower.ends_with(".localdomain")
    {
        return true;
    }
    if let Ok(ip) = bare_host.parse::<IpAddr>() {
        return match ip.to_canonical() {
            IpAddr::V4(v4) => {
                let o = v4.octets();
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.is_multicast()
                    || v4.is_documentation()
                    || o[0] == 0
                    || (o[0] == 100 && (o[1] & 0xc0) == 64)
                    || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                    || (o[0] == 198 && (o[1] & 0xfe) == 18)
                    || o[0] >= 240
            }
            IpAddr::V6(v6) => {
                let s = v6.segments();
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || (s[0] & 0xfe00) == 0xfc00
                    || (s[0] & 0xffc0) == 0xfe80
                    || (s[0] & 0xffc0) == 0xfec0
                    || (s[0] == 0x2001 && s[1] == 0x0db8)
            }
        };
    }
    false
}

fn validate_advertised_api_url(raw: &str, relay_server: &str) -> Option<String> {
    if raw.contains('#') {
        return None;
    }
    let normalized = normalize_api_base(Some(raw))?;
    let uri: Uri = normalized.parse().ok()?;
    let scheme = uri.scheme_str()?;
    let auth = uri.authority()?;
    if auth.as_str().contains('@') || uri.query().is_some() {
        return None;
    }
    let bare_host = uri
        .host()?
        .trim_start_matches('[')
        .trim_end_matches(']');
    if url_matches_relay_host(&normalized, relay_server) {
        if scheme.eq_ignore_ascii_case("https")
            || (scheme.eq_ignore_ascii_case("http") && is_loopback_host(bare_host))
        {
            Some(normalized)
        } else {
            None
        }
    } else if scheme.eq_ignore_ascii_case("https") && !is_blocked_cross_host(bare_host) {
        Some(normalized)
    } else {
        None
    }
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
    let bytes = Limited::new(resp.into_body(), MAX_UPSTREAM_BODY)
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
    let is_https = if uri
        .scheme_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("https"))
    {
        true
    } else if uri
        .scheme_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("http"))
    {
        false
    } else {
        return Err(TransportAttemptErr::Network(
            "unsupported URL scheme".into(),
        ));
    };
    let raw_host = uri
        .host()
        .ok_or_else(|| TransportAttemptErr::Network("missing URL host".into()))?;
    let bare_host = raw_host.trim_start_matches('[').trim_end_matches(']');
    if !is_https && !is_loopback_host(bare_host) {
        return Err(TransportAttemptErr::Tls(
            "plain HTTP is only allowed for loopback hosts".into(),
        ));
    }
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

        let same_relay = url_matches_relay_host(url, relay_server);
        match (trust, same_relay) {
            (TlsTrust::Pinned(fp), true) => {
                let (status, bytes) =
                    attempt_tls(cached_pinned_tls_config(fp), sni, body).await?;
                Ok((status, bytes, None))
            }
            (TlsTrust::Pinned(_), false) | (TlsTrust::FirstUse, false) => {
                let (status, bytes) =
                    attempt_tls(Arc::clone(&WEBPKI_TLS_CONFIG), sni, body).await?;
                Ok((status, bytes, None))
            }
            (TlsTrust::FirstUse, true) => {
                match attempt_tls(Arc::clone(&WEBPKI_TLS_CONFIG), sni.clone(), body.clone()).await
                {
                    Ok((status, bytes)) => Ok((status, bytes, None)),
                    Err(TransportAttemptErr::Tls(_)) => {
                        let (cfg, seen) = tofu_tls_config();
                        let (status, bytes) = attempt_tls(cfg, sni, body).await?;
                        let learned = *seen.lock().unwrap();
                        Ok((status, bytes, learned))
                    }
                    Err(e) => Err(e),
                }
            }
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
    subscription: Option<AccountSubscription>,
    pending_ticket: Option<PendingTicket>,
    last_used: Instant,
    auth_gen: u64,
    ticket_gen: u64,
}

pub struct WsSessionGuard(Arc<WebSession>);

impl Drop for WsSessionGuard {
    fn drop(&mut self) {
        self.0.active_ws.fetch_sub(1, Ordering::AcqRel);
        self.0.touch();
    }
}

pub struct WebSession {
    auth_tx: watch::Sender<Option<String>>,
    active_ws: AtomicUsize,
    inner: Mutex<WebSessionInner>,
}

impl WebSession {
    fn new() -> Self {
        Self {
            auth_tx: watch::Sender::new(None),
            active_ws: AtomicUsize::new(0),
            inner: Mutex::new(WebSessionInner {
                token: None,
                user: None,
                subscription: None,
                pending_ticket: None,
                last_used: Instant::now(),
                auth_gen: 0,
                ticket_gen: 0,
            }),
        }
    }

    pub fn enter_ws(self: &Arc<Self>) -> WsSessionGuard {
        self.active_ws.fetch_add(1, Ordering::AcqRel);
        self.touch();
        WsSessionGuard(Arc::clone(self))
    }

    fn active_ws(&self) -> usize {
        self.active_ws.load(Ordering::Acquire)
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

    fn is_expired(&self, now: Instant, ttl: Duration) -> bool {
        self.active_ws() == 0 && now.saturating_duration_since(self.last_used()) >= ttl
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
            subscription: g.subscription.clone(),
        }
    }

    fn token(&self) -> Option<String> {
        let mut g = self.inner.lock().unwrap();
        g.last_used = Instant::now();
        g.token.clone()
    }

    fn token_with_gen(&self) -> Option<(String, u64)> {
        let mut g = self.inner.lock().unwrap();
        g.last_used = Instant::now();
        g.token.as_ref().map(|t| (t.clone(), g.auth_gen))
    }

    fn set_auth(&self, token: String, user: AccountUser, subscription: Option<AccountSubscription>) {
        {
            let mut g = self.inner.lock().unwrap();
            g.last_used = Instant::now();
            g.token = Some(token.clone());
            g.user = Some(user);
            g.subscription = subscription;
            g.pending_ticket = None;
            g.auth_gen = g.auth_gen.wrapping_add(1);
            g.ticket_gen = g.ticket_gen.wrapping_add(1);
        }
        self.auth_tx.send_replace(Some(token));
    }

    fn update_user_if_gen(
        &self,
        expected_auth_gen: u64,
        expected_token: &str,
        user: AccountUser,
        subscription: Option<AccountSubscription>,
    ) -> bool {
        let mut g = self.inner.lock().unwrap();
        if g.auth_gen != expected_auth_gen || g.token.as_deref() != Some(expected_token) {
            return false;
        }
        g.last_used = Instant::now();
        g.user = Some(user);
        g.subscription = subscription;
        true
    }

    fn clear_auth(&self, clear_ticket: bool) {
        {
            let mut g = self.inner.lock().unwrap();
            g.last_used = Instant::now();
            g.token = None;
            g.user = None;
            g.subscription = None;
            g.auth_gen = g.auth_gen.wrapping_add(1);
            if clear_ticket {
                g.pending_ticket = None;
                g.ticket_gen = g.ticket_gen.wrapping_add(1);
            }
        }
        self.auth_tx.send_replace(None);
    }

    fn clear_auth_if_gen(&self, expected_auth_gen: u64, clear_ticket: bool) -> bool {
        let cleared = {
            let mut g = self.inner.lock().unwrap();
            if g.auth_gen != expected_auth_gen {
                return false;
            }
            g.last_used = Instant::now();
            g.token = None;
            g.user = None;
            g.subscription = None;
            g.auth_gen = g.auth_gen.wrapping_add(1);
            if clear_ticket {
                g.pending_ticket = None;
                g.ticket_gen = g.ticket_gen.wrapping_add(1);
            }
            true
        };
        if cleared {
            self.auth_tx.send_replace(None);
        }
        cleared
    }

    fn set_pending_ticket(&self, ticket: Option<PendingTicket>) {
        let mut g = self.inner.lock().unwrap();
        g.last_used = Instant::now();
        g.pending_ticket = ticket;
        g.ticket_gen = g.ticket_gen.wrapping_add(1);
    }

    fn pending_ticket_with_gen(&self) -> Option<(PendingTicket, u64)> {
        let mut g = self.inner.lock().unwrap();
        g.last_used = Instant::now();
        g.pending_ticket.as_ref().map(|t| (t.clone(), g.ticket_gen))
    }

    fn clear_pending_ticket_if_gen(&self, expected_ticket_gen: u64) -> bool {
        let mut g = self.inner.lock().unwrap();
        if g.ticket_gen != expected_ticket_gen || g.pending_ticket.is_none() {
            return false;
        }
        g.last_used = Instant::now();
        g.pending_ticket = None;
        g.ticket_gen = g.ticket_gen.wrapping_add(1);
        true
    }

    fn approve_ticket_if_gen(
        &self,
        expected_ticket_gen: u64,
        token: String,
        user: AccountUser,
        subscription: Option<AccountSubscription>,
    ) -> bool {
        {
            let mut g = self.inner.lock().unwrap();
            if g.ticket_gen != expected_ticket_gen || g.pending_ticket.is_none() {
                return false;
            }
            g.last_used = Instant::now();
            g.token = Some(token.clone());
            g.user = Some(user);
            g.subscription = subscription;
            g.pending_ticket = None;
            g.auth_gen = g.auth_gen.wrapping_add(1);
            g.ticket_gen = g.ticket_gen.wrapping_add(1);
        }
        self.auth_tx.send_replace(Some(token));
        true
    }
}

#[derive(Default)]
struct SessionPools {
    anon: HashMap<String, Arc<WebSession>>,
    auth: HashMap<String, Arc<WebSession>>,
}

fn prune_pools(pools: &mut SessionPools, now: Instant) {
    pools
        .anon
        .retain(|_, s| !s.is_expired(now, ANON_SESSION_TTL));
    pools
        .auth
        .retain(|_, s| !s.is_expired(now, AUTH_SESSION_TTL));
}

fn evict_idle(pool: &mut HashMap<String, Arc<WebSession>>, max_len: usize) {
    while pool.len() >= max_len {
        let Some(oldest_key) = pool
            .iter()
            .filter(|(_, s)| s.active_ws() == 0)
            .min_by_key(|(_, s)| s.last_used())
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        pool.remove(&oldest_key);
    }
}

pub struct AccountHub {
    link: Arc<LinkConfig>,
    explicit_api_url: Option<String>,
    advertised_api_url: Mutex<Option<String>>,
    sessions: Mutex<SessionPools>,
}

impl AccountHub {
    pub fn new(link: Arc<LinkConfig>, explicit_api_url: Option<String>) -> Self {
        Self {
            link,
            explicit_api_url: normalize_api_base(explicit_api_url.as_deref()),
            advertised_api_url: Mutex::new(None),
            sessions: Mutex::new(SessionPools::default()),
        }
    }

    pub fn set_advertised_api_url(&self, api_url: Option<String>) {
        if self.explicit_api_url.is_some() {
            return;
        }
        let validated = api_url
            .as_deref()
            .and_then(|u| validate_advertised_api_url(u, &self.link.server));
        *self.advertised_api_url.lock().unwrap() = validated;
    }

    pub fn effective_api_url(&self) -> Option<String> {
        self.explicit_api_url
            .clone()
            .or_else(|| self.advertised_api_url.lock().unwrap().clone())
    }

    pub fn get_session(&self, sid: &str) -> Option<Arc<WebSession>> {
        if !is_valid_sid(sid) {
            return None;
        }
        let mut pools = self.sessions.lock().unwrap();
        let now = Instant::now();
        if let Some(s) = pools.auth.get(sid) {
            if s.is_expired(now, AUTH_SESSION_TTL) {
                pools.auth.remove(sid);
                return None;
            }
            s.touch();
            return Some(Arc::clone(s));
        }
        if let Some(s) = pools.anon.get(sid) {
            if s.is_expired(now, ANON_SESSION_TTL) {
                pools.anon.remove(sid);
                return None;
            }
            s.touch();
            return Some(Arc::clone(s));
        }
        None
    }

    pub fn create_anon_session(&self) -> (String, Arc<WebSession>) {
        let mut pools = self.sessions.lock().unwrap();
        prune_pools(&mut pools, Instant::now());
        evict_idle(&mut pools.anon, MAX_ANON_SESSIONS);
        let sid = loop {
            let candidate = generate_sid();
            if !pools.anon.contains_key(&candidate) && !pools.auth.contains_key(&candidate) {
                break candidate;
            }
        };
        let created = Arc::new(WebSession::new());
        pools.anon.insert(sid.clone(), Arc::clone(&created));
        (sid, created)
    }

    fn promote_and_rotate(
        &self,
        old_sid: Option<&str>,
        token: String,
        user: AccountUser,
        subscription: Option<AccountSubscription>,
    ) -> (String, Arc<WebSession>) {
        let mut pools = self.sessions.lock().unwrap();
        prune_pools(&mut pools, Instant::now());
        let session = old_sid
            .filter(|s| is_valid_sid(s))
            .and_then(|sid| pools.anon.remove(sid).or_else(|| pools.auth.remove(sid)))
            .unwrap_or_else(|| Arc::new(WebSession::new()));
        session.set_auth(token, user, subscription);
        evict_idle(&mut pools.auth, MAX_AUTH_SESSIONS);
        let new_sid = loop {
            let candidate = generate_sid();
            if !pools.auth.contains_key(&candidate) && !pools.anon.contains_key(&candidate) {
                break candidate;
            }
        };
        pools.auth.insert(new_sid.clone(), Arc::clone(&session));
        (new_sid, session)
    }

    fn promote_ticket_and_rotate(
        &self,
        old_sid: &str,
        expected_ticket_gen: u64,
        token: String,
        user: AccountUser,
        subscription: Option<AccountSubscription>,
    ) -> Option<(String, Arc<WebSession>)> {
        if !is_valid_sid(old_sid) {
            return None;
        }
        let mut pools = self.sessions.lock().unwrap();
        prune_pools(&mut pools, Instant::now());
        let existing = pools
            .auth
            .get(old_sid)
            .or_else(|| pools.anon.get(old_sid))
            .cloned()?;
        if !existing.approve_ticket_if_gen(expected_ticket_gen, token, user, subscription) {
            return None;
        }
        pools.anon.remove(old_sid);
        pools.auth.remove(old_sid);
        evict_idle(&mut pools.auth, MAX_AUTH_SESSIONS);
        let new_sid = loop {
            let candidate = generate_sid();
            if !pools.auth.contains_key(&candidate) && !pools.anon.contains_key(&candidate) {
                break candidate;
            }
        };
        pools.auth.insert(new_sid.clone(), Arc::clone(&existing));
        Some((new_sid, existing))
    }

    fn demote_if_unauthed(&self, sid: &str) {
        let mut pools = self.sessions.lock().unwrap();
        let should_demote = pools
            .auth
            .get(sid)
            .is_some_and(|s| s.token().is_none());
        if should_demote && let Some(s) = pools.auth.remove(sid)
            && s.active_ws() > 0
        {
            evict_idle(&mut pools.anon, MAX_ANON_SESSIONS);
            pools.anon.insert(sid.to_string(), s);
        }
    }

    fn remove_session(&self, sid: &str) -> Option<Arc<WebSession>> {
        let mut pools = self.sessions.lock().unwrap();
        pools.auth.remove(sid).or_else(|| pools.anon.remove(sid))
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
    let mut found: Option<&str> = None;
    for hv in headers.get_all(COOKIE) {
        let raw = hv.to_str().ok()?;
        for kv in raw.split(';') {
            if let Some(rest) = kv.trim().strip_prefix(SESSION_COOKIE_NAME)
                && let Some(val) = rest.strip_prefix('=')
            {
                if found.is_some() {
                    return None;
                }
                found = Some(val.trim());
            }
        }
    }
    found.filter(|v| is_valid_sid(v)).map(str::to_string)
}

fn build_sid_cookie(sid: &str, secure: bool) -> HeaderValue {
    let secure = if secure { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{SESSION_COOKIE_NAME}={sid}; Path=/; HttpOnly; SameSite=Strict{secure}"
    ))
    .expect("valid sid cookie")
}

fn build_clear_sid_cookie(secure: bool) -> HeaderValue {
    let secure = if secure { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{SESSION_COOKIE_NAME}=; Max-Age=0; Path=/; HttpOnly; SameSite=Strict{secure}"
    ))
    .expect("valid clear sid cookie")
}

pub async fn session_cookie(State(app): State<Arc<App>>, mut req: Request, next: Next) -> Response {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0);
    let conn = req.extensions().get::<Conn>().copied();
    let existing_sid = extract_sid_cookie(req.headers())
        .filter(|sid| app.account.get_session(sid).is_some());
    let should_mint = existing_sid.is_none()
        && matches!(*req.method(), Method::GET | Method::HEAD)
        && matches!(
            req.uri().path(),
            "/" | "/index.html" | "/api/account/state" | "/ws"
        );
    let mut set_cookie = None;
    if let Some(sid_val) = existing_sid {
        req.extensions_mut().insert(WebSid(sid_val));
    } else if should_mint {
        let (sid_val, _session) = app.account.create_anon_session();
        let secure = is_https_request(req.headers(), conn.as_ref(), peer, app.trust_proxy);
        set_cookie = Some(build_sid_cookie(&sid_val, secure));
        req.extensions_mut().insert(WebSid(sid_val));
    }
    let mut res = next.run(req).await;
    if let Some(cookie) = set_cookie {
        res.headers_mut().append(SET_COOKIE, cookie);
    }
    res
}

fn verify_mutation_csrf(
    app: &App,
    headers: &HeaderMap,
    conn: Option<&Conn>,
    peer: Option<SocketAddr>,
) -> Result<(), ApiRejection> {
    if !console::same_origin(headers, conn, peer, app.trust_proxy) {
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
    app.account.get_session(sid).ok_or_else(|| ApiRejection {
        status: StatusCode::BAD_REQUEST,
        err: AccountError::new("missing_session", "missing or expired web console session"),
    })
}

fn require_auth(
    app: &App,
    req_sid: Option<&WebSid>,
) -> Result<(Arc<WebSession>, String, Vec<String>), ApiRejection> {
    let session = req_sid
        .and_then(|s| app.account.get_session(&s.0))
        .ok_or_else(|| AccountError::new("unauthorized", "not signed in"))?;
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
    let normal = Router::new()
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
        .route("/payment", post(post_payment))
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
        .route("/tickets/summary", get(get_ticket_summary))
        .route(
            "/tickets/{id}",
            get(get_ticket_detail).patch(patch_ticket_status),
        )
        .route("/tickets/{id}/read", post(post_ticket_read))
        .route(
            "/tickets/{id}/attachments/{att_id}",
            get(get_ticket_attachment),
        )
        .layer(DefaultBodyLimit::max(1024 * 1024));

    let ticket_uploads = Router::new()
        .route("/tickets", get(get_tickets).post(post_ticket))
        .route("/tickets/{id}/messages", post(post_ticket_reply))
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024));

    normal.merge(ticket_uploads)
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
    if wants_refresh && let Some((token, auth_gen)) = session.token_with_gen() {
        let urls = app.account.candidate_urls()?;
        match app
            .account
            .call_json::<MeResponse>(&urls, Method::GET, "/api/auth/me", Some(&token), None, None)
            .await
        {
            Ok(me) => {
                let _ = session.update_user_if_gen(auth_gen, &token, me.user, me.subscription);
            }
            Err(HttpCallError::Status {
                status: 401 | 403, ..
            }) => {
                if session.clear_auth_if_gen(auth_gen, false)
                    && let Some(sid) = req_sid.as_ref()
                {
                    app.account.demote_if_unauthed(&sid.0.0);
                }
            }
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

fn auth_session_response(
    app: &App,
    session: &WebSession,
    new_sid: Option<String>,
    secure: bool,
) -> Response {
    let mut res = Json(app.account.state_for(session)).into_response();
    if let Some(sid) = new_sid {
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
    csrf_ctx: Option<(&HeaderMap, Option<&Conn>, Option<SocketAddr>)>,
    req_sid: Option<&WebSid>,
    method: Method,
    path: &str,
    body: Option<&serde_json::Value>,
) -> Result<R, ApiRejection> {
    if let Some((h, conn, peer)) = csrf_ctx {
        verify_mutation_csrf(app, h, conn, peer)?;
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
    req_conn: Option<&Conn>,
    req_peer: Option<SocketAddr>,
    req_sid: Option<&WebSid>,
    prefix: &str,
    id: &str,
) -> Result<StatusCode, ApiRejection> {
    verify_mutation_csrf(app, headers, req_conn, req_peer)?;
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

#[allow(clippy::too_many_arguments)]
async fn forward_auth_session(
    app: &Arc<App>,
    headers: &HeaderMap,
    req_sid: Option<&WebSid>,
    req_conn: Option<&Conn>,
    req_peer: Option<SocketAddr>,
    upstream_path: &str,
    payload: serde_json::Value,
) -> Result<Response, ApiRejection> {
    verify_mutation_csrf(app, headers, req_conn, req_peer)?;
    let resp: LoginResponse = post_public(app, upstream_path, &payload).await?;
    let (new_sid, session) = app.account.promote_and_rotate(
        req_sid.map(|s| s.0.as_str()),
        resp.session_token,
        resp.user,
        resp.subscription,
    );
    let secure = is_https_request(headers, req_conn, req_peer, app.trust_proxy);
    Ok(auth_session_response(app, &session, Some(new_sid), secure))
}

async fn post_login(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_sid: Option<axum::Extension<WebSid>>,
    req_conn: Option<axum::Extension<Conn>>,
    Json(body): Json<LoginPayload>,
) -> Result<Response, ApiRejection> {
    let peer = req_peer.map(|e| e.0.0);
    let conn = req_conn.map(|e| e.0);
    verify_mutation_csrf(&app, &headers, conn.as_ref(), peer)?;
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
    let (new_sid, session) = app.account.promote_and_rotate(
        req_sid.as_ref().map(|e| e.0.0.as_str()),
        resp.session_token,
        resp.user,
        resp.subscription,
    );
    let secure = is_https_request(&headers, conn.as_ref(), peer, app.trust_proxy);
    Ok(auth_session_response(
        &app,
        &session,
        Some(new_sid),
        secure,
    ))
}

async fn post_verify_login_email(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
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
        req_peer.map(|e| e.0.0),
        "/api/auth/login/verify",
        payload,
    )
    .await
}

async fn post_send_email_code(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    Json(body): Json<SendEmailCodePayload>,
) -> Result<Json<serde_json::Value>, ApiRejection> {
    verify_mutation_csrf(
        &app,
        &headers,
        req_conn.as_ref().map(|e| &e.0),
        req_peer.map(|e| e.0.0),
    )?;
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
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    Json(body): Json<ConfirmPasswordResetPayload>,
) -> Result<Json<serde_json::Value>, ApiRejection> {
    verify_mutation_csrf(
        &app,
        &headers,
        req_conn.as_ref().map(|e| &e.0),
        req_peer.map(|e| e.0.0),
    )?;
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
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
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
        req_peer.map(|e| e.0.0),
        "/api/auth/register",
        payload,
    )
    .await
}

async fn post_setup(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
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
        req_peer.map(|e| e.0.0),
        "/api/setup",
        payload,
    )
    .await
}

async fn post_browser_start(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
) -> Result<Response, ApiRejection> {
    let peer = req_peer.map(|e| e.0.0);
    let conn = req_conn.map(|e| e.0);
    verify_mutation_csrf(&app, &headers, conn.as_ref(), peer)?;
    let existing = req_sid
        .as_ref()
        .and_then(|s| app.account.get_session(&s.0.0));
    let payload = serde_json::json!({ "clientName": app.link.name });
    let ticket: TicketResponse = post_public(&app, "/api/auth/ticket", &payload).await?;
    let tid = validate_path_segment(&ticket.ticket_id)?.to_string();
    let effective = app.account.effective_api_url();
    let base = resolve_api_url(effective.as_deref(), &app.link.server)?;
    let login_url = format!("{base}/manage/login?ticketId={tid}");
    let (session, new_cookie) = if let Some(s) = existing {
        (s, None)
    } else {
        let (sid, s) = app.account.create_anon_session();
        (s, Some(sid))
    };
    session.set_pending_ticket(Some(PendingTicket {
        ticket_id: tid.clone(),
        poll_secret: ticket.poll_secret,
    }));
    let mut res = Json(BrowserLoginStart {
        ticket_id: tid,
        expires_in_secs: ticket.expires_in_secs,
        login_url,
    })
    .into_response();
    if let Some(sid) = new_cookie {
        let secure = is_https_request(&headers, conn.as_ref(), peer, app.trust_proxy);
        res.headers_mut()
            .append(SET_COOKIE, build_sid_cookie(&sid, secure));
    }
    Ok(res)
}

async fn post_browser_poll(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
) -> Result<Response, ApiRejection> {
    let peer = req_peer.map(|e| e.0.0);
    let conn = req_conn.map(|e| e.0);
    verify_mutation_csrf(&app, &headers, conn.as_ref(), peer)?;
    let sid = req_sid
        .as_ref()
        .map(|e| e.0.0.as_str())
        .filter(|s| is_valid_sid(s))
        .ok_or_else(|| ApiRejection {
            status: StatusCode::BAD_REQUEST,
            err: AccountError::new("missing_session", "missing web console session cookie"),
        })?;
    let session = app.account.get_session(sid).ok_or_else(|| ApiRejection {
        status: StatusCode::BAD_REQUEST,
        err: AccountError::new("missing_session", "missing or expired web console session"),
    })?;
    let (ticket, ticket_gen) = session
        .pending_ticket_with_gen()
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
                    session.clear_pending_ticket_if_gen(ticket_gen);
                    return Err(AccountError::new(
                        "decode_error",
                        "approved ticket response missing token or user",
                    )
                    .into());
                };
                let Some((new_sid, rotated)) =
                    app.account
                        .promote_ticket_and_rotate(sid, ticket_gen, token, user, resp.subscription)
                else {
                    return Err(AccountError::new(
                        "no_pending_ticket",
                        "pending browser login was cancelled or superseded",
                    )
                    .into());
                };
                let mut res = Json(BrowserLoginPoll {
                    status: "approved".into(),
                    state: Some(app.account.state_for(&rotated)),
                })
                .into_response();
                let secure = is_https_request(&headers, conn.as_ref(), peer, app.trust_proxy);
                res.headers_mut()
                    .append(SET_COOKIE, build_sid_cookie(&new_sid, secure));
                return Ok(res);
            }
            if resp.status == "expired" {
                session.clear_pending_ticket_if_gen(ticket_gen);
            }
            Ok(Json(BrowserLoginPoll {
                status: resp.status,
                state: None,
            })
            .into_response())
        }
        Err(HttpCallError::Status { status: 404, err }) => {
            session.clear_pending_ticket_if_gen(ticket_gen);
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
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
) -> Result<StatusCode, ApiRejection> {
    verify_mutation_csrf(
        &app,
        &headers,
        req_conn.as_ref().map(|e| &e.0),
        req_peer.map(|e| e.0.0),
    )?;
    let session = require_session(&app, req_sid.as_ref().map(|e| &e.0))?;
    session.set_pending_ticket(None);
    Ok(StatusCode::NO_CONTENT)
}

async fn post_logout(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
) -> Result<Response, ApiRejection> {
    let peer = req_peer.map(|e| e.0.0);
    let conn = req_conn.map(|e| e.0);
    verify_mutation_csrf(&app, &headers, conn.as_ref(), peer)?;
    let sid_str = req_sid
        .as_ref()
        .map(|e| e.0.0.as_str())
        .filter(|s| is_valid_sid(s));
    let removed = sid_str.and_then(|sid| app.account.remove_session(sid));
    let token = removed.as_ref().and_then(|s| s.token());
    if let Some(ref session) = removed {
        session.clear_auth(true);
    }
    if let (Some(tok), Ok(urls)) = (token, app.account.candidate_urls()) {
        let _ = app
            .account
            .call_raw(&urls, Method::POST, "/api/auth/logout", Some(&tok), None, None)
            .await;
    }
    let state = removed.as_deref().map_or_else(
        || {
            let empty = WebSession::new();
            app.account.state_for(&empty)
        },
        |s| app.account.state_for(s),
    );
    let mut res = Json(state).into_response();
    let secure = is_https_request(&headers, conn.as_ref(), peer, app.trust_proxy);
    res.headers_mut()
        .append(SET_COOKIE, build_clear_sid_cookie(secure));
    Ok(res)
}

async fn post_payment(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Json(action): Json<airhand_link::account::PaymentAction>,
) -> Result<Json<serde_json::Value>, ApiRejection> {
    let (method, path, body) = action.request().map_err(ApiRejection::from)?;
    let method = match method {
        airhand_link::account::PaymentMethod::Get => Method::GET,
        airhand_link::account::PaymentMethod::Post => Method::POST,
    };
    Ok(Json(authed_json(
        &app,
        Some((&headers, req_conn.as_ref().map(|e| &e.0), req_peer.map(|e| e.0.0))),
        req_sid.as_ref().map(|e| &e.0),
        method,
        &path,
        body.as_ref(),
    ).await?))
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
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<OwnedDevice>, ApiRejection> {
    let id = validate_path_segment(&id)?;
    let res: DeviceWrapper = authed_json(
        &app,
        Some((
            &headers,
            req_conn.as_ref().map(|e| &e.0),
            req_peer.map(|e| e.0.0),
        )),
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
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiRejection> {
    authed_delete_id(
        &app,
        &headers,
        req_conn.as_ref().map(|e| &e.0),
        req_peer.map(|e| e.0.0),
        req_sid.as_ref().map(|e| &e.0),
        "/api/devices/owned/",
        &id,
    )
    .await
}

async fn post_saved(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<SavedDevice>, ApiRejection> {
    let res: SavedWrapper = authed_json(
        &app,
        Some((
            &headers,
            req_conn.as_ref().map(|e| &e.0),
            req_peer.map(|e| e.0.0),
        )),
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
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<SavedDevice>, ApiRejection> {
    let id = validate_path_segment(&id)?;
    let res: SavedWrapper = authed_json(
        &app,
        Some((
            &headers,
            req_conn.as_ref().map(|e| &e.0),
            req_peer.map(|e| e.0.0),
        )),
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
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiRejection> {
    authed_delete_id(
        &app,
        &headers,
        req_conn.as_ref().map(|e| &e.0),
        req_peer.map(|e| e.0.0),
        req_sid.as_ref().map(|e| &e.0),
        "/api/devices/saved/",
        &id,
    )
    .await
}

async fn post_group(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<DeviceGroup>, ApiRejection> {
    let res: GroupWrapper = authed_json(
        &app,
        Some((
            &headers,
            req_conn.as_ref().map(|e| &e.0),
            req_peer.map(|e| e.0.0),
        )),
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
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<DeviceGroup>, ApiRejection> {
    let id = validate_path_segment(&id)?;
    let res: GroupWrapper = authed_json(
        &app,
        Some((
            &headers,
            req_conn.as_ref().map(|e| &e.0),
            req_peer.map(|e| e.0.0),
        )),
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
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiRejection> {
    authed_delete_id(
        &app,
        &headers,
        req_conn.as_ref().map(|e| &e.0),
        req_peer.map(|e| e.0.0),
        req_sid.as_ref().map(|e| &e.0),
        "/api/devices/groups/",
        &id,
    )
    .await
}

#[derive(Deserialize, Default)]
struct TicketListQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    offset: Option<usize>,
}

async fn get_tickets(
    State(app): State<Arc<App>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Query(query): Query<TicketListQuery>,
) -> Result<Json<TicketListResponse>, ApiRejection> {
    let mut params = Vec::new();
    if let Some(s) = query.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!("status={}", encode_query_component(s)));
    }
    if let Some(q_val) = query.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        params.push(format!("q={}", encode_query_component(q_val)));
    }
    if let Some(lim) = query.limit {
        params.push(format!("limit={lim}"));
    }
    if let Some(off) = query.offset {
        params.push(format!("offset={off}"));
    }
    let path = if params.is_empty() {
        "/api/tickets".to_string()
    } else {
        format!("/api/tickets?{}", params.join("&"))
    };
    let res: TicketListResponse = authed_json(
        &app,
        None,
        req_sid.as_ref().map(|e| &e.0),
        Method::GET,
        &path,
        None,
    )
    .await?;
    Ok(Json(res))
}

async fn get_ticket_summary(
    State(app): State<Arc<App>>,
    req_sid: Option<axum::Extension<WebSid>>,
) -> Result<Json<TicketUnreadSummary>, ApiRejection> {
    let res: TicketUnreadSummary = authed_json(
        &app,
        None,
        req_sid.as_ref().map(|e| &e.0),
        Method::GET,
        "/api/tickets/summary",
        None,
    )
    .await?;
    Ok(Json(res))
}

async fn post_ticket(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Json(body): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<TicketDetail>), ApiRejection> {
    let res: TicketDetailWrapper = authed_json(
        &app,
        Some((
            &headers,
            req_conn.as_ref().map(|e| &e.0),
            req_peer.map(|e| e.0.0),
        )),
        req_sid.as_ref().map(|e| &e.0),
        Method::POST,
        "/api/tickets",
        Some(&body),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(res.ticket)))
}

async fn get_ticket_detail(
    State(app): State<Arc<App>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
) -> Result<Json<TicketDetail>, ApiRejection> {
    let id = validate_path_segment(&id)?;
    let res: TicketDetailWrapper = authed_json(
        &app,
        None,
        req_sid.as_ref().map(|e| &e.0),
        Method::GET,
        &format!("/api/tickets/{id}"),
        None,
    )
    .await?;
    Ok(Json(res.ticket))
}

async fn post_ticket_reply(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<TicketReplyResponse>), ApiRejection> {
    let id = validate_path_segment(&id)?;
    let res: TicketReplyResponse = authed_json(
        &app,
        Some((
            &headers,
            req_conn.as_ref().map(|e| &e.0),
            req_peer.map(|e| e.0.0),
        )),
        req_sid.as_ref().map(|e| &e.0),
        Method::POST,
        &format!("/api/tickets/{id}/messages"),
        Some(&body),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(res)))
}

async fn patch_ticket_status(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<TicketSummary>, ApiRejection> {
    let id = validate_path_segment(&id)?;
    let res: TicketSummaryWrapper = authed_json(
        &app,
        Some((
            &headers,
            req_conn.as_ref().map(|e| &e.0),
            req_peer.map(|e| e.0.0),
        )),
        req_sid.as_ref().map(|e| &e.0),
        Method::PATCH,
        &format!("/api/tickets/{id}"),
        Some(&body),
    )
    .await?;
    Ok(Json(res.ticket))
}

async fn post_ticket_read(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    req_conn: Option<axum::Extension<Conn>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
) -> Result<Json<TicketReadResponse>, ApiRejection> {
    let id = validate_path_segment(&id)?;
    let res: TicketReadResponse = authed_json(
        &app,
        Some((
            &headers,
            req_conn.as_ref().map(|e| &e.0),
            req_peer.map(|e| e.0.0),
        )),
        req_sid.as_ref().map(|e| &e.0),
        Method::POST,
        &format!("/api/tickets/{id}/read"),
        Some(&serde_json::json!({})),
    )
    .await?;
    Ok(Json(res))
}

async fn get_ticket_attachment(
    State(app): State<Arc<App>>,
    req_sid: Option<axum::Extension<WebSid>>,
    Path((id, att_id)): Path<(String, String)>,
) -> Result<Json<TicketAttachmentData>, ApiRejection> {
    let id = validate_path_segment(&id)?;
    let att_id = validate_path_segment(&att_id)?;
    let res: TicketAttachmentData = authed_json(
        &app,
        None,
        req_sid.as_ref().map(|e| &e.0),
        Method::GET,
        &format!("/api/tickets/{id}/attachments/{att_id}?format=json"),
        None,
    )
    .await?;
    Ok(Json(res))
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
        let (sid, sess) = hub.create_anon_session();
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
            None,
        );
        assert_eq!(rx.borrow().as_deref(), Some("ahs_secret"));

        let mut headers = HeaderMap::new();
        headers.insert(
            COOKIE,
            HeaderValue::from_str(&format!("foo=bar; {SESSION_COOKIE_NAME}={sid}; x=1")).unwrap(),
        );
        assert_eq!(extract_sid_cookie(&headers).as_deref(), Some(sid.as_str()));

        let mut dup_headers = HeaderMap::new();
        dup_headers.insert(
            COOKIE,
            HeaderValue::from_str(&format!(
                "{SESSION_COOKIE_NAME}={sid}; {SESSION_COOKIE_NAME}={sid}"
            ))
            .unwrap(),
        );
        assert_eq!(extract_sid_cookie(&dup_headers), None);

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
            trust_proxy: false,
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
        let rx = app.account.get_session(&sid).unwrap().subscribe_token();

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
        let rotated_set_cookie = ok_login
            .headers()
            .get(SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let login_cookie_pair = rotated_set_cookie.split(';').next().unwrap().to_string();
        let new_sid = login_cookie_pair
            .strip_prefix(&format!("{SESSION_COOKIE_NAME}="))
            .unwrap()
            .to_string();
        assert_ne!(new_sid, sid);
        assert!(app.account.get_session(&sid).is_none());
        assert_eq!(rx.borrow().as_deref(), Some("ahs_test_123"));

        // Pre-rotation SID must no longer authenticate requests.
        let stale_devs = router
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
        assert_eq!(stale_devs.status(), StatusCode::UNAUTHORIZED);

        let devs = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/account/devices")
                    .header(COOKIE, &login_cookie_pair)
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
                    .header(COOKIE, &login_cookie_pair)
                    .header("x-airhand-web", "1")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(logout.status(), StatusCode::OK);
        let cleared_cookie = logout
            .headers()
            .get(SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(cleared_cookie.contains("Max-Age=0"), "{cleared_cookie}");
        assert!(app.account.get_session(&new_sid).is_none());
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
            trust_proxy: false,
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
        let rx = app.account.get_session(&sid).unwrap().subscribe_token();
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
        let setup_cookie = ok_setup
            .headers()
            .get(SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let setup_sid = setup_cookie
            .split(';')
            .next()
            .unwrap()
            .strip_prefix(&format!("{SESSION_COOKIE_NAME}="))
            .unwrap()
            .to_string();
        assert_ne!(setup_sid, sid);
        assert!(app.account.get_session(&sid).is_none());
        assert!(app.account.get_session(&setup_sid).is_some());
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
            trust_proxy: false,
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
        let rx = app.account.get_session(&sid).unwrap().subscribe_token();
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

    #[tokio::test]
    async fn pinned_or_fallback_tls_config_accepts_ca_signed_https_and_rejects_untrusted_self_signed() {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio_rustls::TlsAcceptor;

        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let _ = rustls::crypto::ring::default_provider().install_default();

        // Build test CA and CA-signed leaf cert for 127.0.0.1
        let mut ca_params = rcgen::CertificateParams::default();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca_params.key_usages = vec![
            rcgen::KeyUsagePurpose::KeyCertSign,
            rcgen::KeyUsagePurpose::CrlSign,
        ];
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let ca = rcgen::CertifiedIssuer::self_signed(ca_params, ca_key).unwrap();

        let mut leaf_params =
            rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
        leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = leaf_params.signed_by(&leaf_key, &ca).unwrap();

        // Self-signed cert (not signed by the test CA)
        let self_signed =
            rcgen::generate_simple_self_signed(vec!["airhand".to_string()]).unwrap();
        let self_der = CertificateDer::from(self_signed.cert.der().to_vec());
        let self_fp: [u8; 32] = Sha256::digest(self_der.as_ref()).into();

        // Untrusted self-signed cert
        let untrusted =
            rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
        let untrusted_der = CertificateDer::from(untrusted.cert.der().to_vec());

        let mut roots = RootCertStore::empty();
        roots.add(ca.der().clone()).unwrap();
        let fallback = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
            .build()
            .expect("test webpki verifier") as Arc<dyn ServerCertVerifier>;

        async fn spawn_tls_server(
            provider: Arc<rustls::crypto::CryptoProvider>,
            cert: CertificateDer<'static>,
            key: PrivatePkcs8KeyDer<'static>,
        ) -> (SocketAddr, tokio::task::JoinHandle<()>) {
            let srv_cfg = Arc::new(
                rustls::ServerConfig::builder_with_provider(provider)
                    .with_safe_default_protocol_versions()
                    .unwrap()
                    .with_no_client_auth()
                    .with_single_cert(vec![cert], key.into())
                    .unwrap(),
            );
            let acceptor = TlsAcceptor::from(srv_cfg);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let task = tokio::spawn(async move {
                if let Ok((sock, _)) = listener.accept().await
                    && let Ok(mut tls) = acceptor.accept(sock).await
                {
                    let mut buf = [0u8; 64];
                    let _ = tls.read(&mut buf).await;
                    let _ = tls.write_all(b"ok").await;
                    let _ = tls.shutdown().await;
                }
            });
            (addr, task)
        }

        async fn connect_tls(addr: SocketAddr, cfg: Arc<ClientConfig>) -> std::io::Result<()> {
            let tcp = TcpStream::connect(addr).await?;
            let sni = ServerName::try_from("127.0.0.1".to_string()).unwrap();
            let mut tls = TlsConnector::from(cfg).connect(sni, tcp).await?;
            tls.write_all(b"hi").await?;
            let mut buf = [0u8; 8];
            let n = tls.read(&mut buf).await?;
            assert_eq!(&buf[..n], b"ok");
            Ok(())
        }

        let unrelated_fp = [0x42u8; 32];

        // 1. CA-signed server cert (SAN 127.0.0.1) with unrelated pinned relay fp -> succeeds
        let (ca_addr, ca_task) = spawn_tls_server(
            provider.clone(),
            leaf.der().clone(),
            PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
        )
        .await;
        let cfg_ca = pinned_or_fallback_tls_config(unrelated_fp, Arc::clone(&fallback));
        assert!(connect_tls(ca_addr, cfg_ca).await.is_ok());
        let _ = ca_task.await;

        // 2. Matching self-signed cert with its own pinned fp -> succeeds
        let (self_addr, self_task) = spawn_tls_server(
            provider.clone(),
            self_der,
            PrivatePkcs8KeyDer::from(self_signed.signing_key.serialize_der()),
        )
        .await;
        let cfg_self = pinned_or_fallback_tls_config(self_fp, Arc::clone(&fallback));
        assert!(connect_tls(self_addr, cfg_self).await.is_ok());
        let _ = self_task.await;

        // 3. Untrusted self-signed cert with mismatched fp -> handshake fails
        let (bad_addr, bad_task) = spawn_tls_server(
            provider,
            untrusted_der,
            PrivatePkcs8KeyDer::from(untrusted.signing_key.serialize_der()),
        )
        .await;
        let cfg_bad = pinned_or_fallback_tls_config(unrelated_fp, fallback);
        assert!(connect_tls(bad_addr, cfg_bad).await.is_err());
        let _ = bad_task.await;
    }

    #[tokio::test]
    async fn anon_session_flood_does_not_evict_auth_and_rejects_client_sids() {
        let link = Arc::new(LinkConfig::new("127.0.0.1:4433", "", "Airhand Web", "linux").unwrap());
        let hub = Arc::new(AccountHub::new(link.clone(), None));
        let (auth_sid, _) = hub.promote_and_rotate(
            None,
            "tok_keep".into(),
            AccountUser {
                id: "u_keep".into(),
                username: "keeper".into(),
                display_name: "Keeper".into(),
                email: String::new(),
                email_verified: false,
                role: "user".into(),
            },
            None,
        );
        let app = Arc::new(App {
            link,
            auth: None,
            identity: airhand_link::secure::Identity::generate(),
            account: hub.clone(),
            trust_proxy: false,
        });
        let tmp = std::env::temp_dir().join(format!(
            "airhand-web-flood-{}-{:08x}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(tmp.join("assets")).unwrap();
        std::fs::write(tmp.join("index.html"), "<html>ok</html>").unwrap();
        std::fs::write(tmp.join("assets/app.js"), "console.log(1);").unwrap();
        let router = crate::http::router(app, &tmp);

        // Static asset gets immutable cache and does NOT mint a session cookie.
        let asset_res = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/assets/app.js")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(asset_res.status(), StatusCode::OK);
        assert_eq!(
            asset_res
                .headers()
                .get(axum::http::header::CACHE_CONTROL)
                .unwrap(),
            "public, max-age=31536000, immutable"
        );
        assert!(asset_res.headers().get(SET_COOKIE).is_none());

        // Missing asset (404) must NOT receive immutable caching.
        let miss_res = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/assets/missing.js")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            miss_res
                .headers()
                .get(axum::http::header::CACHE_CONTROL)
                .unwrap(),
            "no-store"
        );

        // Client-invented 64-hex SID is rejected and replaced by a server-minted SID.
        let invented = "deadbeef".repeat(8);
        let state_res = router
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/account/state")
                    .header(COOKIE, format!("{SESSION_COOKIE_NAME}={invented}"))
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(state_res.status(), StatusCode::OK);
        assert!(hub.get_session(&invented).is_none());
        let minted = state_res
            .headers()
            .get(SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(!minted.contains(&invented));

        // Exhaust anon pool capacity and verify authenticated session survives untouched.
        for _ in 0..(MAX_ANON_SESSIONS + 50) {
            let _ = hub.create_anon_session();
        }
        assert!(hub.get_session(&auth_sid).is_some());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn active_websocket_session_is_not_evicted_by_anon_capacity() {
        let link = Arc::new(LinkConfig::new("127.0.0.1:4433", "", "Web", "linux").unwrap());
        let hub = AccountHub::new(link, None);
        let (ws_sid, ws_sess) = hub.create_anon_session();
        let ws_guard = ws_sess.enter_ws();
        for _ in 0..(MAX_ANON_SESSIONS + 25) {
            let _ = hub.create_anon_session();
        }
        assert!(hub.get_session(&ws_sid).is_some());
        drop(ws_guard);
    }

    #[test]
    fn advertised_api_url_blocks_imds_private_cross_host_and_preserves_explicit() {
        let link =
            Arc::new(LinkConfig::new("relay.example.com:4433", "", "Web", "linux").unwrap());
        let hub_explicit = AccountHub::new(link.clone(), Some("https://explicit.example.com".into()));
        hub_explicit.set_advertised_api_url(Some("https://other.example.com".into()));
        assert_eq!(
            hub_explicit.effective_api_url().as_deref(),
            Some("https://explicit.example.com")
        );

        let hub = AccountHub::new(link, None);
        for bad in [
            "http://169.254.169.254/latest/meta-data",
            "https://169.254.169.254",
            "https://10.0.0.5:8091",
            "https://[fc00::1]:8091",
            "https://127.0.0.1:8091",
            "http://relay.example.com:8091",
            "https://user@api.example.com",
            "https://api.example.com?x=1",
        ] {
            hub.set_advertised_api_url(Some(bad.into()));
            assert_eq!(hub.effective_api_url(), None, "should reject {bad}");
        }
        hub.set_advertised_api_url(Some("https://api.example.com:8443/".into()));
        assert_eq!(
            hub.effective_api_url().as_deref(),
            Some("https://api.example.com:8443")
        );

        let local_link = Arc::new(LinkConfig::new("127.0.0.1:4433", "", "Web", "linux").unwrap());
        let local_hub = AccountHub::new(local_link, None);
        local_hub.set_advertised_api_url(Some("http://127.0.0.1:8091".into()));
        assert_eq!(
            local_hub.effective_api_url().as_deref(),
            Some("http://127.0.0.1:8091")
        );
    }

    #[tokio::test]
    async fn non_loopback_http_and_not_found_status_mapping() {
        let err = attempt_url(
            "relay.example.com:4433",
            "http://192.0.2.10:8091",
            TlsTrust::FirstUse,
            &Method::GET,
            "/api/health",
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, TransportAttemptErr::Tls(_)));

        let rej = ApiRejection::from(AccountError::new("not_found", "missing resource"));
        assert_eq!(rej.status, StatusCode::NOT_FOUND);
    }

    #[test]
    fn cas_generation_guards_prevent_stale_refresh_and_cancelled_ticket_races() {
        let link = Arc::new(LinkConfig::new("127.0.0.1:4433", "", "Web", "linux").unwrap());
        let hub = AccountHub::new(link, None);
        let (_sid, sess) = hub.create_anon_session();
        let user1 = AccountUser {
            id: "u1".into(),
            username: "alice".into(),
            display_name: "Alice".into(),
            email: String::new(),
            email_verified: false,
            role: "user".into(),
        };
        let user2 = AccountUser {
            id: "u2".into(),
            username: "bob".into(),
            display_name: "Bob".into(),
            email: String::new(),
            email_verified: false,
            role: "user".into(),
        };

        sess.set_auth("tok1".into(), user1.clone(), None);
        let (tok1, gen1) = sess.token_with_gen().unwrap();
        assert_eq!(tok1, "tok1");

        // Re-login rotates auth_gen before stale refresh finishes.
        sess.set_auth("tok2".into(), user2, None);
        assert!(!sess.update_user_if_gen(gen1, "tok1", user1, None));
        assert!(!sess.clear_auth_if_gen(gen1, false));
        assert_eq!(sess.token().as_deref(), Some("tok2"));

        // Cancelled pending ticket cannot be approved with stale ticket_gen.
        sess.set_pending_ticket(Some(PendingTicket {
            ticket_id: "tid1".into(),
            poll_secret: "sec1".into(),
        }));
        let (_pt, tgen) = sess.pending_ticket_with_gen().unwrap();
        sess.set_pending_ticket(None);
        assert!(!sess.approve_ticket_if_gen(
            tgen,
            "tok3".into(),
            AccountUser {
                id: "u3".into(),
                username: "carol".into(),
                display_name: "Carol".into(),
                email: String::new(),
                email_verified: false,
                role: "user".into(),
            },
            None,
        ));
        assert_eq!(sess.token().as_deref(), Some("tok2"));
    }

    #[tokio::test]
    async fn web_ticket_proxy_roundtrip_and_4mib_upload_limit() {
        let sample_summary = serde_json::json!({
            "id": "t1",
            "ticketNo": 1001,
            "category": "connection",
            "status": "open",
            "priority": "normal",
            "subject": "Web feedback",
            "clientPlatform": "web",
            "clientVersion": "0.6.0",
            "clientOs": "Linux",
            "hasDiagnostics": false,
            "lastMessageAt": 100,
            "lastMessagePreview": "hello",
            "lastReplyBy": "user",
            "userUnread": 0,
            "closedAt": null,
            "createdAt": 100,
            "updatedAt": 100
        });
        let sample_detail = serde_json::json!({
            "id": "t1",
            "ticketNo": 1001,
            "category": "connection",
            "status": "open",
            "priority": "normal",
            "subject": "Web feedback",
            "clientPlatform": "web",
            "clientVersion": "0.6.0",
            "clientOs": "Linux",
            "hasDiagnostics": false,
            "lastMessageAt": 100,
            "lastMessagePreview": "hello",
            "lastReplyBy": "user",
            "userUnread": 0,
            "closedAt": null,
            "createdAt": 100,
            "updatedAt": 100,
            "diagnosticsJson": "{}",
            "diagnosticsLog": "",
            "messages": []
        });
        let upstream_detail = sample_detail.clone();
        let upstream_detail2 = sample_detail.clone();
        let upstream_summary = sample_summary.clone();
        let upstream_summary2 = sample_summary.clone();

        let upstream = Router::new()
            .route(
                "/api/tickets",
                get(move || {
                    let s = upstream_summary.clone();
                    async move {
                        Json(serde_json::json!({
                            "tickets": [s],
                            "total": 1,
                            "unreadCount": 1,
                            "openCount": 1
                        }))
                    }
                })
                .post(move || {
                    let d = upstream_detail.clone();
                    async move { (StatusCode::CREATED, Json(serde_json::json!({ "ticket": d }))) }
                }),
            )
            .route(
                "/api/tickets/summary",
                get(|| async { Json(serde_json::json!({ "unreadCount": 1, "openCount": 1 })) }),
            )
            .route(
                "/api/tickets/{id}",
                get(move || {
                    let d = upstream_detail2.clone();
                    async move { Json(serde_json::json!({ "ticket": d })) }
                })
                .patch(move || {
                    let s = upstream_summary2.clone();
                    async move { Json(serde_json::json!({ "ticket": s })) }
                }),
            )
            .route(
                "/api/tickets/{id}/read",
                post(|| async { Json(serde_json::json!({ "ok": true, "unreadCount": 0 })) }),
            )
            .route(
                "/api/tickets/{id}/attachments/{att_id}",
                get(|| async {
                    Json(serde_json::json!({
                        "mimeType": "image/png",
                        "dataUrl": "data:image/png;base64,iVBORw0KGgo="
                    }))
                }),
            )
            .layer(DefaultBodyLimit::max(4 * 1024 * 1024));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, upstream).await;
        });

        let link = Arc::new(LinkConfig::new("127.0.0.1:4433", "", "Airhand Web", "linux").unwrap());
        let hub = Arc::new(AccountHub::new(link.clone(), Some(format!("http://{addr}"))));
        let (sid, sess) = hub.create_anon_session();
        sess.set_auth(
            "ahs_tok".into(),
            AccountUser {
                id: "u1".into(),
                username: "alice".into(),
                display_name: "Alice".into(),
                email: String::new(),
                email_verified: false,
                role: "user".into(),
            },
            None,
        );
        let app = Arc::new(App {
            link,
            auth: None,
            identity: airhand_link::secure::Identity::generate(),
            account: hub,
            trust_proxy: false,
        });
        let tmp = std::env::temp_dir().join(format!("airhand-web-ticket-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let router = crate::http::router(app, &tmp);
        let cookie_pair = format!("{SESSION_COOKIE_NAME}={sid}");

        let sum_res = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/account/tickets/summary")
                    .header(COOKIE, &cookie_pair)
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(sum_res.status(), StatusCode::OK);

        let list_res = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/account/tickets?status=active&q=hello%20world")
                    .header(COOKIE, &cookie_pair)
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_res.status(), StatusCode::OK);

        // Large payload (> 1.4 MiB) succeeds through 4 MiB upload override
        let large_b64 = "A".repeat(1_500_000);
        let big_body = serde_json::json!({
            "category": "connection",
            "subject": "Large web upload",
            "body": "Screenshot attached",
            "attachments": [{ "filename": "shot.png", "dataBase64": large_b64 }]
        })
        .to_string();
        let create_res = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method(Method::POST)
                    .uri("/api/account/tickets")
                    .header(COOKIE, &cookie_pair)
                    .header(CONTENT_TYPE, "application/json")
                    .header("X-Airhand-Web", "1")
                    .body(axum::body::Body::from(big_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_res.status(), StatusCode::CREATED);

        let att_res = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/account/tickets/t1/attachments/att1")
                    .header(COOKIE, &cookie_pair)
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(att_res.status(), StatusCode::OK);
        let att_bytes = att_res.into_body().collect().await.unwrap().to_bytes();
        let att_json: serde_json::Value = serde_json::from_slice(&att_bytes).unwrap();
        assert_eq!(att_json["mimeType"], "image/png");

        // Invalid path segment rejected
        let bad_seg = router
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/account/tickets/bad..id")
                    .header(COOKIE, &cookie_pair)
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_seg.status(), StatusCode::BAD_REQUEST);
    }
}
