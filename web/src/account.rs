//! 网页控制台服务端账号状态与控制面代理。
//!
//! 浏览器只与 `airhand-web` 同源通信（经 HttpOnly 会话 Cookie `airhand_web_sid` +
//! `X-Airhand-Web: 1` CSRF 防护）；用户的 `ahs_...` 会话令牌仅保存在 `airhand-web` 内存中，
//! 并通过 `watch` 通道实时同步给同一浏览器会话打开的所有 `/ws` 控制端标签页。

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use airhand_link::LinkConfig;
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
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ALL_VERSIONS, ClientConfig, RootCertStore};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio_rustls::TlsConnector;

use crate::console;
use crate::http::{App, Conn};

const SESSION_COOKIE_NAME: &str = "airhand_web_sid";
const MAX_WEB_SESSIONS: usize = 256;
const API_PORT: u16 = 8091;
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct WebSid(pub String);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccountError {
    pub code: String,
    pub message: String,
}

impl AccountError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccountUser {
    pub id: String,
    pub username: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub email_verified: bool,
    #[serde(default)]
    pub role: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EmailAuthStatus {
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub verify_on_register: bool,
    #[serde(default)]
    pub verify_on_login: bool,
    #[serde(default)]
    pub password_reset_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LoginChallenge {
    pub requires_email_verification: bool,
    pub challenge_token: String,
    #[serde(default)]
    pub masked_email: String,
    #[serde(default)]
    pub needs_email_binding: bool,
    #[serde(default)]
    pub expires_in_secs: u64,
    #[serde(default)]
    pub cooldown_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccountState {
    pub server: String,
    pub api_url: Option<String>,
    pub resolved_api_url: Option<String>,
    pub signed_in: bool,
    pub user: Option<AccountUser>,
    pub host_bound: Option<serde_json::Value>,
    pub pending_ticket: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OAuthProviders {
    #[serde(default)]
    pub google: bool,
    #[serde(default)]
    pub github: bool,
    #[serde(default)]
    pub wechat: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ServerAuthInfo {
    #[serde(default)]
    pub needs_setup: bool,
    #[serde(default)]
    pub registration_mode: String,
    #[serde(default)]
    pub guest_relay_kbps: u64,
    #[serde(default)]
    pub public_api_url: Option<String>,
    #[serde(default = "default_oauth_providers")]
    pub oauth: OAuthProviders,
    #[serde(default)]
    pub email: EmailAuthStatus,
}

fn default_oauth_providers() -> OAuthProviders {
    OAuthProviders {
        google: false,
        github: false,
        wechat: false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserLoginStart {
    pub ticket_id: String,
    pub expires_in_secs: u64,
    pub login_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserLoginPoll {
    pub status: String,
    pub state: Option<AccountState>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OwnedDevice {
    pub id: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub owner_username: String,
    #[serde(default)]
    pub group_id: Option<String>,
    #[serde(default)]
    pub code: u32,
    pub hostname: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub host_key: String,
    #[serde(default)]
    pub prefs: serde_json::Value,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub last_seen_at: i64,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub active_sessions: usize,
    #[serde(default)]
    pub live_name: Option<String>,
    #[serde(default)]
    pub live_os: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavedDevice {
    pub id: String,
    #[serde(default)]
    pub group_id: Option<String>,
    pub code: u32,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub host_name: String,
    #[serde(default)]
    pub host_os: String,
    #[serde(default)]
    pub host_key: String,
    #[serde(default)]
    pub resume_token: Option<Vec<u8>>,
    #[serde(default)]
    pub prefs: serde_json::Value,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceGroup {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CloudDevicesSnapshot {
    #[serde(default)]
    pub owned_devices: Vec<OwnedDevice>,
    #[serde(default)]
    pub saved_devices: Vec<SavedDevice>,
    #[serde(default)]
    pub groups: Vec<DeviceGroup>,
}

// ───────────────────────────── URL 解析与 TLS 指纹校验 ─────────────────────────────

fn is_valid_http_base(url: &str) -> bool {
    let Ok(uri) = url.parse::<Uri>() else {
        return false;
    };
    let Some(scheme) = uri.scheme_str() else {
        return false;
    };
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
        return false;
    }
    uri.authority().is_some_and(|a| !a.host().is_empty())
}

fn normalize_api_base(url: Option<&str>) -> Option<String> {
    url.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_end_matches('/'))
        .filter(|s| is_valid_http_base(s))
        .map(str::to_string)
}

fn extract_relay_host(relay_server: &str) -> Option<(String, bool)> {
    let s = relay_server.trim();
    if s.is_empty() {
        return None;
    }
    let bare = if let Some(rest) = s.strip_prefix('[') {
        rest.split_once(']')?.0.trim()
    } else if s.matches(':').count() == 1 {
        s.split_once(':')?.0.trim()
    } else {
        s
    };
    if bare.is_empty()
        || bare
            .chars()
            .any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        return None;
    }
    let is_loopback =
        bare.eq_ignore_ascii_case("localhost") || bare == "127.0.0.1" || bare == "::1";
    let formatted = if bare.contains(':') {
        format!("[{bare}]")
    } else {
        bare.to_string()
    };
    Some((formatted, is_loopback))
}

pub fn resolve_api_url(
    explicit_or_advertised: Option<&str>,
    relay_server: &str,
) -> Result<String, AccountError> {
    if let Some(base) = normalize_api_base(explicit_or_advertised) {
        return Ok(base);
    }
    let (host, _) = extract_relay_host(relay_server).ok_or_else(|| {
        AccountError::new(
            "invalid_server",
            "cannot determine control-plane HTTP URL from server address",
        )
    })?;
    Ok(format!("https://{host}:{API_PORT}"))
}

fn candidate_api_urls(
    explicit_or_advertised: Option<&str>,
    relay_server: &str,
) -> Result<Vec<String>, AccountError> {
    let primary = resolve_api_url(explicit_or_advertised, relay_server)?;
    let mut urls = vec![primary.clone()];
    if normalize_api_base(explicit_or_advertised).is_none()
        && let Some((host, true)) = extract_relay_host(relay_server)
    {
        let fallback = format!("http://{host}:{API_PORT}");
        if fallback != primary {
            urls.push(fallback);
        }
    }
    Ok(urls)
}

#[derive(Debug)]
struct PinnedVerifier {
    expected: [u8; 32],
    algs: WebPkiSupportedAlgorithms,
}

impl PinnedVerifier {
    fn new(expected: [u8; 32]) -> Self {
        Self {
            expected,
            algs: rustls::crypto::ring::default_provider().signature_verification_algorithms,
        }
    }
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let digest: [u8; 32] = Sha256::digest(end_entity.as_ref()).into();
        if digest == self.expected {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::Other(rustls::OtherError(Arc::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "server certificate fingerprint mismatch",
                )))),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algs.supported_schemes()
    }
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

fn pinned_tls_config(fp: [u8; 32]) -> Arc<ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Arc::new(
        ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(ALL_VERSIONS)
            .expect("all TLS versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedVerifier::new(fp)))
            .with_no_client_auth(),
    )
}

// ───────────────────────────── 异步 HTTP 客户端 ─────────────────────────────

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

#[derive(Deserialize)]
struct ServerApiErrorBody {
    #[serde(default)]
    error: String,
    #[serde(default)]
    message: String,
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

async fn attempt_url(
    url: &str,
    fp: Option<[u8; 32]>,
    method: &Method,
    path: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<Bytes>,
) -> Result<(u16, Bytes), TransportAttemptErr> {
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
            return send_once(
                tcp,
                &host_header,
                method,
                &req_uri,
                token,
                extra_header,
                body,
            )
            .await;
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
            Ok(ok) => Ok(ok),
            Err(TransportAttemptErr::Tls(_)) if fp.is_some() => {
                attempt_tls(pinned_tls_config(fp.unwrap()), sni, body).await
            }
            Err(e) => Err(e),
        }
    })
    .await
    .map_err(|_| TransportAttemptErr::Network("request timed out".into()))?
}

async fn request_raw(
    base_urls: &[String],
    fp: Option<[u8; 32]>,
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
            base,
            fp,
            &method,
            path,
            token,
            extra_header,
            body_bytes.clone(),
        )
        .await
        {
            Ok((status, bytes)) => {
                if status >= 400 {
                    let parsed = serde_json::from_slice::<ServerApiErrorBody>(&bytes).ok();
                    let code = parsed
                        .as_ref()
                        .map(|p| p.error.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(if status == 401 {
                            "unauthorized"
                        } else {
                            "http_error"
                        })
                        .to_string();
                    let message = parsed
                        .as_ref()
                        .map(|p| p.message.as_str())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("HTTP {status}"));
                    return Err(HttpCallError::Status {
                        status,
                        err: AccountError::new(code, message),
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

async fn request_json<R: DeserializeOwned>(
    base_urls: &[String],
    fp: Option<[u8; 32]>,
    method: Method,
    path: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<&serde_json::Value>,
) -> Result<R, HttpCallError> {
    let (_status, bytes) =
        request_raw(base_urls, fp, method, path, token, extra_header, body).await?;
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

// ───────────────────────────── 会话状态与 Cookie ─────────────────────────────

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

    fn current_fingerprint(&self) -> Option<[u8; 32]> {
        match &self.link.trust {
            Trust::Pinned(fp) => Some(*fp),
            Trust::FirstUse(store) => store.load(&self.link.server),
        }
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

/// 为浏览器会话签发 HttpOnly 随机 `airhand_web_sid` Cookie。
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
) -> Result<(Arc<WebSession>, String, Vec<String>, Option<[u8; 32]>), ApiRejection> {
    let session = require_session(app, req_sid)?;
    let token = session
        .token()
        .ok_or_else(|| AccountError::new("unauthorized", "not signed in"))?;
    let urls = app.account.candidate_urls()?;
    let fp = app.account.current_fingerprint();
    Ok((session, token, urls, fp))
}

fn validate_path_segment(id: &str) -> Result<(), ApiRejection> {
    let s = id.trim();
    if s.is_empty()
        || s.contains('/')
        || s.contains('\\')
        || s.contains('?')
        || s.contains('#')
        || s.contains("..")
        || s.chars().any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        return Err(ApiRejection {
            status: StatusCode::BAD_REQUEST,
            err: AccountError::new("bad_request", "invalid resource identifier"),
        });
    }
    Ok(())
}

// ───────────────────────────── 上游响应 DTO ─────────────────────────────

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MeResponse {
    user: AccountUser,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginResponse {
    user: AccountUser,
    session_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TicketResponse {
    ticket_id: String,
    poll_secret: String,
    expires_in_secs: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PollTicketResponse {
    status: String,
    token: Option<String>,
    user: Option<AccountUser>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceWrapper {
    device: OwnedDevice,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedWrapper {
    device: SavedDevice,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupWrapper {
    group: DeviceGroup,
}

// ───────────────────────────── Axum 路由与 Handler ─────────────────────────────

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
        let fp = app.account.current_fingerprint();
        match request_json::<MeResponse>(
            &urls,
            fp,
            Method::GET,
            "/api/auth/me",
            Some(&token),
            None,
            None,
        )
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
    let fp = app.account.current_fingerprint();
    let info: ServerAuthInfo =
        request_json(&urls, fp, Method::GET, "/api/health", None, None, None).await?;
    if let Some(public_url) = info.public_api_url.clone() {
        app.account.set_advertised_api_url(Some(public_url));
    }
    Ok(Json(info))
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
    let (session, new_cookie) = match req_sid {
        Some(sid) if is_valid_sid(&sid.0) => (app.account.get_or_create_session(&sid.0), None),
        _ => {
            let sid = generate_sid();
            let s = app.account.get_or_create_session(&sid);
            (s, Some(sid))
        }
    };
    let urls = app.account.candidate_urls()?;
    let fp = app.account.current_fingerprint();
    let resp: LoginResponse = request_json(
        &urls,
        fp,
        Method::POST,
        upstream_path,
        None,
        None,
        Some(&payload),
    )
    .await?;
    session.set_auth(resp.session_token, resp.user);
    let mut res = Json(app.account.state_for(&session)).into_response();
    if let Some(sid) = new_cookie {
        let secure = req_conn.is_some_and(|c| c.tls);
        res.headers_mut()
            .append(SET_COOKIE, build_sid_cookie(&sid, secure));
    }
    Ok(res)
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
    if let Some(lang) = body
        .lang
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("lang".into(), serde_json::Value::String(lang.to_string()));
    }
    let urls = app.account.candidate_urls()?;
    let fp = app.account.current_fingerprint();
    let raw: serde_json::Value = request_json(
        &urls,
        fp,
        Method::POST,
        "/api/auth/login",
        None,
        None,
        Some(&payload),
    )
    .await?;
    if raw
        .get("requiresEmailVerification")
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        let challenge: LoginChallenge = serde_json::from_value(raw).map_err(|e| {
            ApiRejection::from(HttpCallError::Other(AccountError::new(
                "decode_error",
                format!("invalid server JSON: {e}"),
            )))
        })?;
        return Ok(Json(challenge).into_response());
    }
    let resp: LoginResponse = serde_json::from_value(raw).map_err(|e| {
        ApiRejection::from(HttpCallError::Other(AccountError::new(
            "decode_error",
            format!("invalid server JSON: {e}"),
        )))
    })?;
    let (session, new_cookie) = match req_sid.as_ref().map(|e| &e.0) {
        Some(sid) if is_valid_sid(&sid.0) => (app.account.get_or_create_session(&sid.0), None),
        _ => {
            let sid = generate_sid();
            let s = app.account.get_or_create_session(&sid);
            (s, Some(sid))
        }
    };
    session.set_auth(resp.session_token, resp.user);
    let mut res = Json(app.account.state_for(&session)).into_response();
    if let Some(sid) = new_cookie {
        let secure = req_conn.is_some_and(|c| c.tls);
        res.headers_mut()
            .append(SET_COOKIE, build_sid_cookie(&sid, secure));
    }
    Ok(res)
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
    if let Some(email) = body
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("email".into(), serde_json::Value::String(email.to_string()));
    }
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
    let mut payload = serde_json::json!({
        "purpose": body.purpose.trim(),
    });
    if let Some(obj) = payload.as_object_mut() {
        if let Some(email) = body
            .email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            obj.insert("email".into(), serde_json::Value::String(email.to_string()));
        }
        if let Some(tok) = body
            .challenge_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            obj.insert(
                "challengeToken".into(),
                serde_json::Value::String(tok.to_string()),
            );
        }
        if let Some(lang) = body
            .lang
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            obj.insert("lang".into(), serde_json::Value::String(lang.to_string()));
        }
    }
    let urls = app.account.candidate_urls()?;
    let fp = app.account.current_fingerprint();
    let res: serde_json::Value = request_json(
        &urls,
        fp,
        Method::POST,
        "/api/auth/email/send-code",
        None,
        None,
        Some(&payload),
    )
    .await?;
    Ok(Json(res))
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
    let urls = app.account.candidate_urls()?;
    let fp = app.account.current_fingerprint();
    let res: serde_json::Value = request_json(
        &urls,
        fp,
        Method::POST,
        "/api/auth/password-reset/confirm",
        None,
        None,
        Some(&payload),
    )
    .await?;
    Ok(Json(res))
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
    if let Some(obj) = payload.as_object_mut() {
        if let Some(name) = body
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            obj.insert(
                "displayName".into(),
                serde_json::Value::String(name.to_string()),
            );
        }
        if let Some(code) = body
            .invite_code
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            obj.insert(
                "inviteCode".into(),
                serde_json::Value::String(code.to_string()),
            );
        }
        if let Some(email) = body
            .email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            obj.insert(
                "email".into(),
                serde_json::Value::String(email.to_string()),
            );
        }
        if let Some(code) = body
            .email_code
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            obj.insert(
                "emailCode".into(),
                serde_json::Value::String(code.to_string()),
            );
        }
    }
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
    if let Some(obj) = payload.as_object_mut()
        && let Some(name) = body
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        obj.insert(
            "displayName".into(),
            serde_json::Value::String(name.to_string()),
        );
    }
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
    let urls = app.account.candidate_urls()?;
    let fp = app.account.current_fingerprint();
    let payload = serde_json::json!({ "clientName": app.link.name });
    let ticket: TicketResponse = request_json(
        &urls,
        fp,
        Method::POST,
        "/api/auth/ticket",
        None,
        None,
        Some(&payload),
    )
    .await?;
    let effective = app.account.effective_api_url();
    let base = resolve_api_url(effective.as_deref(), &app.link.server)?;
    let login_url = format!("{base}/login?ticketId={}", ticket.ticket_id);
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
    validate_path_segment(&ticket.ticket_id)?;
    let urls = app.account.candidate_urls()?;
    let fp = app.account.current_fingerprint();
    let path = format!("/api/auth/ticket/{}", ticket.ticket_id);
    match request_json::<PollTicketResponse>(
        &urls,
        fp,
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
    let token = session.token();
    if let (Some(tok), Ok(urls)) = (token, app.account.candidate_urls()) {
        let fp = app.account.current_fingerprint();
        let _ = request_raw(
            &urls,
            fp,
            Method::POST,
            "/api/auth/logout",
            Some(&tok),
            None,
            None,
        )
        .await;
    }
    session.clear_auth(true);
    Ok(Json(app.account.state_for(&session)))
}

async fn get_devices(
    State(app): State<Arc<App>>,
    req_sid: Option<axum::Extension<WebSid>>,
) -> Result<Json<CloudDevicesSnapshot>, ApiRejection> {
    let (_session, token, urls, fp) = require_auth(&app, req_sid.as_ref().map(|e| &e.0))?;
    let snap: CloudDevicesSnapshot = request_json(
        &urls,
        fp,
        Method::GET,
        "/api/devices",
        Some(&token),
        None,
        None,
    )
    .await?;
    Ok(Json(snap))
}

async fn patch_owned(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    Path(id): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<OwnedDevice>, ApiRejection> {
    verify_mutation_csrf(&headers)?;
    validate_path_segment(&id)?;
    let (_session, token, urls, fp) = require_auth(&app, req_sid.as_ref().map(|e| &e.0))?;
    let path = format!("/api/devices/owned/{id}");
    let res: DeviceWrapper = request_json(
        &urls,
        fp,
        Method::PATCH,
        &path,
        Some(&token),
        None,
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
    verify_mutation_csrf(&headers)?;
    validate_path_segment(&id)?;
    let (_session, token, urls, fp) = require_auth(&app, req_sid.as_ref().map(|e| &e.0))?;
    let path = format!("/api/devices/owned/{id}");
    let _ = request_raw(&urls, fp, Method::DELETE, &path, Some(&token), None, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn post_saved(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<SavedDevice>, ApiRejection> {
    verify_mutation_csrf(&headers)?;
    let (_session, token, urls, fp) = require_auth(&app, req_sid.as_ref().map(|e| &e.0))?;
    let res: SavedWrapper = request_json(
        &urls,
        fp,
        Method::POST,
        "/api/devices/saved",
        Some(&token),
        None,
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
    verify_mutation_csrf(&headers)?;
    validate_path_segment(&id)?;
    let (_session, token, urls, fp) = require_auth(&app, req_sid.as_ref().map(|e| &e.0))?;
    let path = format!("/api/devices/saved/{id}");
    let res: SavedWrapper = request_json(
        &urls,
        fp,
        Method::PATCH,
        &path,
        Some(&token),
        None,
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
    verify_mutation_csrf(&headers)?;
    validate_path_segment(&id)?;
    let (_session, token, urls, fp) = require_auth(&app, req_sid.as_ref().map(|e| &e.0))?;
    let path = format!("/api/devices/saved/{id}");
    let _ = request_raw(&urls, fp, Method::DELETE, &path, Some(&token), None, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn post_group(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    req_sid: Option<axum::Extension<WebSid>>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<DeviceGroup>, ApiRejection> {
    verify_mutation_csrf(&headers)?;
    let (_session, token, urls, fp) = require_auth(&app, req_sid.as_ref().map(|e| &e.0))?;
    let res: GroupWrapper = request_json(
        &urls,
        fp,
        Method::POST,
        "/api/devices/groups",
        Some(&token),
        None,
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
    verify_mutation_csrf(&headers)?;
    validate_path_segment(&id)?;
    let (_session, token, urls, fp) = require_auth(&app, req_sid.as_ref().map(|e| &e.0))?;
    let path = format!("/api/devices/groups/{id}");
    let res: GroupWrapper = request_json(
        &urls,
        fp,
        Method::PATCH,
        &path,
        Some(&token),
        None,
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
    verify_mutation_csrf(&headers)?;
    validate_path_segment(&id)?;
    let (_session, token, urls, fp) = require_auth(&app, req_sid.as_ref().map(|e| &e.0))?;
    let path = format!("/api/devices/groups/{id}");
    let _ = request_raw(&urls, fp, Method::DELETE, &path, Some(&token), None, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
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

        // 1. 首次 GET 设置 session cookie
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

        // 2. 缺少 X-Airhand-Web 必须被 CSRF 防护拒绝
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

        // 3. 携带 X-Airhand-Web 完成登录，watch 通道收到令牌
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

        // 4. 代理获取云端设备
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

        // 5. 退出登录清空 watch 通道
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

        // 1. 缺少 X-Airhand-Web 时注册请求被拒绝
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

        // 2. 携带 X-Airhand-Web 注册并自动下发会话 Cookie 与 watch 令牌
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

        // 3. 首次初始化接口转发到 /api/setup 并更新令牌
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
}
