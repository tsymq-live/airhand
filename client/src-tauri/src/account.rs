//! 桌面客户端账号体系：HTTP 控制面客户端、自签名证书 SHA-256 指纹校验、登录态 / 设备绑定管理，
//! 以及云端设备与分组管理接口。

use std::convert::TryInto;
use std::fmt;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ALL_VERSIONS, ClientConfig, ClientConnection, StreamOwned};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};
use tokio::sync::watch;
use ureq::http::Method;
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{
    Buffers, ConnectProxyConnector, ConnectionDetails, Connector, Either, LazyBuffers,
    NextTimeout, RustlsConnector, SocksConnector, TcpConnector, Transport, TransportAdapter,
};
use ureq::{Agent, Error as UreqError};

use crate::config::{self, AccountAuth};
use crate::status::BoundAccount;
use crate::{CONSOLE, update};

const API_PORT: u16 = 8091;
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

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

impl fmt::Display for AccountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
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
pub struct SendEmailCodeResult {
    pub ok: bool,
    #[serde(default)]
    pub expires_in_secs: u64,
    #[serde(default)]
    pub cooldown_secs: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum LoginOutcome {
    Challenge(LoginChallenge),
    SignedIn(AccountState),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccountState {
    pub server: String,
    pub api_url: Option<String>,
    pub resolved_api_url: Option<String>,
    pub signed_in: bool,
    pub user: Option<AccountUser>,
    pub host_bound: Option<BoundAccount>,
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

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDevicePatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefs: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertSavedDeviceInput {
    #[serde(skip_serializing_if = "Option::is_none")]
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_token: Option<Vec<u8>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefs: Option<serde_json::Value>,
}

// ───────────────────────────── URL 解析与本地回退 ─────────────────────────────

fn is_valid_http_base(url: &str) -> bool {
    let Ok(uri) = url.parse::<ureq::http::Uri>() else {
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

/// 推算 HTTP 控制面基址：优先使用服务器在 `ServerHello` / 登录会话里宣告的 `api_url`，
/// 否则从当前中转服务器地址 `host:port` 拼出 `https://{host}:8091`
pub fn resolve_api_url(
    advertised: Option<&str>,
    relay_server: &str,
) -> Result<String, AccountError> {
    if let Some(raw) = advertised.map(str::trim).filter(|s| !s.is_empty()) {
        let stripped = raw.trim_end_matches('/');
        if is_valid_http_base(stripped) {
            return Ok(stripped.to_string());
        }
    }
    let (host, _loopback) = extract_relay_host(relay_server).ok_or_else(|| {
        AccountError::new(
            "invalid_server",
            "cannot determine control-plane HTTP URL from server address",
        )
    })?;
    Ok(format!("https://{host}:{API_PORT}"))
}

fn candidate_api_urls(
    advertised: Option<&str>,
    relay_server: &str,
) -> Result<Vec<String>, AccountError> {
    let primary = resolve_api_url(advertised, relay_server)?;
    let mut urls = vec![primary.clone()];
    // 若未由服务器显式指定 api_url 且目标为本机回环地址，允许 https://...:8091 连接失败时回退到 http://...:8091
    if advertised.map(str::trim).is_none_or(str::is_empty)
        && let Some((host, true)) = extract_relay_host(relay_server)
    {
        let fallback = format!("http://{host}:{API_PORT}");
        if fallback != primary {
            urls.push(fallback);
        }
    }
    Ok(urls)
}

// ───────────────────────────── TLS 指纹校验连接器 ─────────────────────────────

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

struct PinnedRustlsConnector {
    config: Arc<ClientConfig>,
    target_host: String,
    target_port: u16,
}

impl fmt::Debug for PinnedRustlsConnector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PinnedRustlsConnector")
            .field("target_host", &self.target_host)
            .field("target_port", &self.target_port)
            .finish()
    }
}

impl PinnedRustlsConnector {
    fn new(expected: [u8; 32], target_host: String, target_port: u16) -> Self {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = Arc::new(PinnedVerifier::new(expected));
        let config = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(ALL_VERSIONS)
            .expect("all TLS versions")
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth();
        Self {
            config: Arc::new(config),
            target_host,
            target_port,
        }
    }
}

struct PinnedTlsTransport {
    buffers: LazyBuffers,
    stream: StreamOwned<ClientConnection, TransportAdapter>,
}

impl fmt::Debug for PinnedTlsTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PinnedTlsTransport")
            .field("inner", &self.stream.sock.inner())
            .finish()
    }
}

impl Transport for PinnedTlsTransport {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), UreqError> {
        self.stream.get_mut().set_timeout(timeout);
        let output = &self.buffers.output()[..amount];
        self.stream.write_all(output)?;
        Ok(())
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, UreqError> {
        self.stream.get_mut().set_timeout(timeout);
        let input = self.buffers.input_append_buf();
        let amount = self.stream.read(input)?;
        self.buffers.input_appended(amount);
        Ok(amount > 0)
    }

    fn is_open(&mut self) -> bool {
        self.stream.get_mut().get_mut().is_open()
    }

    fn is_tls(&self) -> bool {
        true
    }
}

impl<In: Transport> Connector<In> for PinnedRustlsConnector {
    type Out = Either<In, PinnedTlsTransport>;

    fn connect(
        &self,
        details: &ConnectionDetails,
        chained: Option<In>,
    ) -> Result<Option<Self::Out>, UreqError> {
        let Some(transport) = chained else {
            return Err(UreqError::ConnectionFailed);
        };
        if !details.needs_tls() || transport.is_tls() {
            return Ok(Some(Either::A(transport)));
        }
        let authority = details
            .uri
            .authority()
            .ok_or(UreqError::Tls("missing URI authority"))?;
        let host = authority
            .host()
            .trim_start_matches('[')
            .trim_end_matches(']');
        let port = authority.port_u16().unwrap_or(443);
        // 若正在通过 ConnectProxyConnector 连接 HTTPS 代理服务器本身，放行给后续 RustlsConnector 按系统根证书校验
        if !host.eq_ignore_ascii_case(&self.target_host) || port != self.target_port {
            return Ok(Some(Either::A(transport)));
        }
        let name_borrowed: ServerName<'_> = host
            .try_into()
            .map_err(|_| UreqError::Tls("invalid TLS server name"))?;
        let name = name_borrowed.to_owned();
        let mut conn = ClientConnection::new(Arc::clone(&self.config), name)?;
        let mut sock = TransportAdapter::new(
            Box::new(transport) as Box<dyn Transport>,
            details.current_time.clone(),
        );
        sock.set_timeout(details.timeout);
        conn.complete_io(&mut sock)?;
        let stream = StreamOwned { conn, sock };
        let buffers = LazyBuffers::new(
            details.config.input_buffer_size(),
            details.config.output_buffer_size(),
        );
        Ok(Some(Either::B(PinnedTlsTransport { buffers, stream })))
    }
}

#[derive(Clone)]
pub struct ApiClient;

enum HttpCallError {
    Status { status: u16, err: AccountError },
    Other(AccountError),
}

impl From<HttpCallError> for AccountError {
    fn from(value: HttpCallError) -> Self {
        match value {
            HttpCallError::Status { err, .. } | HttpCallError::Other(err) => err,
        }
    }
}

#[derive(Deserialize)]
struct ServerApiErrorBody {
    #[serde(default)]
    error: String,
    #[serde(default)]
    message: String,
}

impl ApiClient {
    pub fn new() -> Self {
        Self
    }

    fn base_config(target_url: &str) -> Result<ureq::config::Config, HttpCallError> {
        let proxy = config::proxy_config()
            .to_ureq_proxy(target_url)
            .map_err(|e| HttpCallError::Other(AccountError::new("proxy_error", format!("{e:#}"))))?;
        Ok(Agent::config_builder()
            .https_only(false)
            .http_status_as_error(false)
            .proxy(proxy)
            .timeout_global(Some(HTTP_TIMEOUT))
            .build())
    }

    fn build_default_agent(target_url: &str) -> Result<Agent, HttpCallError> {
        Ok(Agent::new_with_config(Self::base_config(target_url)?))
    }

    fn build_pinned_agent(fp: [u8; 32], target_url: &str) -> Result<Agent, HttpCallError> {
        let uri: ureq::http::Uri = target_url.parse().map_err(|e| {
            HttpCallError::Other(AccountError::new("invalid_url", format!("{e}")))
        })?;
        let authority = uri.authority().ok_or_else(|| {
            HttpCallError::Other(AccountError::new("invalid_url", "missing URI authority"))
        })?;
        let target_host = authority
            .host()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        let target_port = authority.port_u16().unwrap_or(443);
        let connector = ()
            .chain(SocksConnector::default())
            .chain(ConnectProxyConnector::default())
            .chain(TcpConnector::default())
            .chain(PinnedRustlsConnector::new(fp, target_host, target_port))
            .chain(RustlsConnector::default());
        Ok(Agent::with_parts(
            Self::base_config(target_url)?,
            connector,
            DefaultResolver::default(),
        ))
    }

    fn call_once(
        agent: &Agent,
        url: &str,
        method: &Method,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&[u8]>,
    ) -> Result<ureq::http::Response<ureq::Body>, UreqError> {
        let mut req = ureq::http::Request::builder()
            .method(method.clone())
            .uri(url)
            .header("Accept", "application/json");
        if let Some(t) = token {
            req = req.header("Authorization", format!("Bearer {t}"));
        }
        if let Some((k, v)) = extra_header {
            req = req.header(k, v);
        }
        if let Some(bytes) = body {
            let req = req
                .header("Content-Type", "application/json")
                .body(bytes)
                .map_err(UreqError::Http)?;
            agent.run(req)
        } else {
            let req = req.body(()).map_err(UreqError::Http)?;
            agent.run(req)
        }
    }

    fn request_raw(
        &self,
        base_urls: &[String],
        fp: Option<[u8; 32]>,
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
    ) -> Result<(u16, Vec<u8>), HttpCallError> {
        let body_bytes = match body {
            Some(v) => Some(serde_json::to_vec(v).map_err(|e| {
                HttpCallError::Other(AccountError::new("encode_error", e.to_string()))
            })?),
            None => None,
        };
        let mut last_err: Option<AccountError> = None;
        for base in base_urls {
            let url = format!("{}{path}", base.trim_end_matches('/'));
            let default_agent = Self::build_default_agent(&url)?;
            let res = match Self::call_once(
                &default_agent,
                &url,
                &method,
                token,
                extra_header,
                body_bytes.as_deref(),
            ) {
                Ok(r) => Ok(r),
                Err(UreqError::Tls(_)) if fp.is_some() => {
                    let pinned = Self::build_pinned_agent(fp.unwrap(), &url)?;
                    Self::call_once(
                        &pinned,
                        &url,
                        &method,
                        token,
                        extra_header,
                        body_bytes.as_deref(),
                    )
                }
                Err(e) => Err(e),
            };
            match res {
                Ok(mut resp) => {
                    let status = resp.status().as_u16();
                    let bytes = resp.body_mut().read_to_vec().map_err(|e| {
                        HttpCallError::Other(AccountError::new("network_error", e.to_string()))
                    })?;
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
                Err(UreqError::Tls(msg)) => {
                    last_err = Some(AccountError::new("tls_error", msg.to_string()));
                }
                Err(e) => {
                    last_err = Some(AccountError::new("network_error", e.to_string()));
                }
            }
        }
        Err(HttpCallError::Other(last_err.unwrap_or_else(|| {
            AccountError::new("network_error", "request failed")
        })))
    }

    fn request_json<R: DeserializeOwned>(
        &self,
        base_urls: &[String],
        fp: Option<[u8; 32]>,
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
    ) -> Result<R, HttpCallError> {
        let (_status, bytes) =
            self.request_raw(base_urls, fp, method, path, token, extra_header, body)?;
        let payload = if bytes.is_empty() {
            b"{}".as_slice()
        } else {
            bytes.as_slice()
        };
        serde_json::from_slice(payload).map_err(|e| {
            HttpCallError::Other(AccountError::new(
                "decode_error",
                format!("invalid server JSON: {e}"),
            ))
        })
    }
}

// ───────────────────────────── AccountManager ─────────────────────────────

#[derive(Clone)]
struct PendingTicket {
    server: String,
    ticket_id: String,
    poll_secret: String,
}

struct AccountInner {
    server: String,
    advertised_api_url: Option<String>,
    session: Option<AccountAuth>,
    host_bound: Option<BoundAccount>,
    pending_ticket: Option<PendingTicket>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginResponse {
    user: AccountUser,
    session_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MeResponse {
    user: AccountUser,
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
struct BindDeviceResponse {
    device_token: String,
    device: OwnedDevice,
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

pub struct AccountManager {
    inner: Mutex<AccountInner>,
    auth_tx: watch::Sender<Option<String>>,
    app_handle: Mutex<Option<AppHandle>>,
    client: ApiClient,
}

impl AccountManager {
    pub fn new(
        server: String,
        session: Option<AccountAuth>,
        host_bound: Option<BoundAccount>,
    ) -> Self {
        let token = session.as_ref().map(|s| s.token.clone());
        let advertised_api_url = session.as_ref().and_then(|s| s.api_url.clone());
        Self {
            inner: Mutex::new(AccountInner {
                server,
                advertised_api_url,
                session,
                host_bound,
                pending_ticket: None,
            }),
            auth_tx: watch::Sender::new(token),
            app_handle: Mutex::new(None),
            client: ApiClient::new(),
        }
    }

    pub fn attach_app(&self, handle: AppHandle) {
        *self.app_handle.lock().unwrap() = Some(handle);
    }

    pub fn subscribe_token(&self) -> watch::Receiver<Option<String>> {
        self.auth_tx.subscribe()
    }

    pub fn state(&self) -> AccountState {
        let g = self.inner.lock().unwrap();
        let resolved_api_url = resolve_api_url(g.advertised_api_url.as_deref(), &g.server).ok();
        let user = g.session.as_ref().map(|s| AccountUser {
            id: s.user_id.clone(),
            username: s.username.clone(),
            display_name: s.display_name.clone(),
            email: String::new(),
            email_verified: false,
            role: s.role.clone(),
        });
        AccountState {
            server: g.server.clone(),
            api_url: g.advertised_api_url.clone(),
            resolved_api_url,
            signed_in: g.session.is_some(),
            user,
            host_bound: g.host_bound.clone(),
            pending_ticket: g.pending_ticket.is_some(),
        }
    }

    pub fn emit_changed(&self) {
        let state = self.state();
        if let Some(app) = self.app_handle.lock().unwrap().as_ref() {
            let _ = app.emit_to(CONSOLE, "account-changed", &state);
        }
    }

    pub fn on_server_switched(&self, server: String) {
        let session = config::account_session(&server);
        let host_bound = config::host_binding(&server).map(|b| BoundAccount {
            device_id: b.device_id,
            user_id: b.user_id,
            username: b.username,
        });
        let advertised = session.as_ref().and_then(|s| s.api_url.clone());
        let token = session.as_ref().map(|s| s.token.clone());
        {
            let mut g = self.inner.lock().unwrap();
            g.server = server;
            g.advertised_api_url = advertised;
            g.session = session;
            g.host_bound = host_bound;
            g.pending_ticket = None;
        }
        let _ = self.auth_tx.send(token);
        self.emit_changed();
    }

    pub fn set_advertised_api_url(&self, api_url: Option<String>) {
        let normalized = api_url
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty());
        let changed = {
            let mut g = self.inner.lock().unwrap();
            let diff = g.advertised_api_url != normalized;
            if diff {
                g.advertised_api_url = normalized;
            }
            diff
        };
        if changed {
            self.emit_changed();
        }
    }

    pub fn set_host_bound(&self, bound: Option<BoundAccount>) {
        let changed = {
            let mut g = self.inner.lock().unwrap();
            let diff = g.host_bound != bound;
            if diff {
                g.host_bound = bound;
            }
            diff
        };
        if changed {
            self.emit_changed();
        }
    }

    pub fn current_host_device_id(&self) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .host_bound
            .as_ref()
            .map(|b| b.device_id.clone())
            .filter(|s| !s.is_empty())
    }

    fn base_urls_and_fp(&self) -> Result<(String, Vec<String>, Option<[u8; 32]>), AccountError> {
        let (server, advertised) = {
            let g = self.inner.lock().unwrap();
            (g.server.clone(), g.advertised_api_url.clone())
        };
        let urls = candidate_api_urls(advertised.as_deref(), &server)?;
        let fp = config::current_server_fingerprint();
        Ok((server, urls, fp))
    }

    fn auth_context(
        &self,
    ) -> Result<(String, Vec<String>, Option<[u8; 32]>, String), AccountError> {
        let (server, advertised, token) = {
            let g = self.inner.lock().unwrap();
            let token = g
                .session
                .as_ref()
                .map(|s| s.token.clone())
                .ok_or_else(|| AccountError::new("unauthorized", "not signed in"))?;
            (g.server.clone(), g.advertised_api_url.clone(), token)
        };
        let urls = candidate_api_urls(advertised.as_deref(), &server)?;
        let fp = config::current_server_fingerprint();
        Ok((server, urls, fp, token))
    }

    pub fn prepare_session_update(
        &self,
        server: &str,
        next: Option<&AccountAuth>,
    ) -> Result<Vec<String>, AccountError> {
        config::prepare_account_sessions(server, next)
            .map_err(|e| AccountError::new("config_error", format!("{e:#}")))
    }

    pub fn apply_session(&self, expected_server: &str, next: Option<AccountAuth>) {
        let token = {
            let mut g = self.inner.lock().unwrap();
            if g.server != expected_server {
                return;
            }
            if let Some(auth) = &next
                && auth.api_url.is_some()
            {
                g.advertised_api_url = auth.api_url.clone();
            }
            let tok = next.as_ref().map(|a| a.token.clone());
            g.session = next;
            if tok.is_some() {
                g.pending_ticket = None;
            }
            tok
        };
        let _ = self.auth_tx.send(token);
        self.emit_changed();
    }

    pub fn refresh_profile(
        &self,
    ) -> Result<
        (
            AccountState,
            Option<(String, Option<AccountAuth>, Vec<String>)>,
        ),
        AccountError,
    > {
        let (server, urls, fp, token) = self.auth_context()?;
        match self.client.request_json::<MeResponse>(
            &urls,
            fp,
            Method::GET,
            "/api/auth/me",
            Some(&token),
            None,
            None,
        ) {
            Ok(me) => {
                let advertised = self.inner.lock().unwrap().advertised_api_url.clone();
                let updated = AccountAuth {
                    server: server.clone(),
                    api_url: advertised,
                    token,
                    user_id: me.user.id,
                    username: me.user.username,
                    display_name: me.user.display_name,
                    role: me.user.role,
                };
                let entries = self.prepare_session_update(&server, Some(&updated))?;
                self.apply_session(&server, Some(updated.clone()));
                Ok((self.state(), Some((server, Some(updated), entries))))
            }
            Err(HttpCallError::Status {
                status: 401 | 403, ..
            }) => {
                let entries = self.prepare_session_update(&server, None)?;
                self.apply_session(&server, None);
                Ok((self.state(), Some((server, None, entries))))
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn server_info(&self) -> Result<ServerAuthInfo, AccountError> {
        let (_server, urls, fp) = self.base_urls_and_fp()?;
        let info: ServerAuthInfo =
            self.client
                .request_json(&urls, fp, Method::GET, "/api/health", None, None, None)?;
        if let Some(public_url) = info.public_api_url.clone() {
            self.set_advertised_api_url(Some(public_url));
        }
        Ok(info)
    }

    fn finish_auth_session(
        &self,
        server: String,
        resp: LoginResponse,
    ) -> Result<(AccountState, String, Vec<String>), AccountError> {
        let advertised = self.inner.lock().unwrap().advertised_api_url.clone();
        let auth = AccountAuth {
            server: server.clone(),
            api_url: advertised,
            token: resp.session_token,
            user_id: resp.user.id,
            username: resp.user.username,
            display_name: resp.user.display_name,
            role: resp.user.role,
        };
        let entries = self.prepare_session_update(&server, Some(&auth))?;
        self.apply_session(&server, Some(auth));
        Ok((self.state(), server, entries))
    }

    pub fn login_password(
        &self,
        username: String,
        password: String,
        lang: Option<String>,
    ) -> Result<(LoginOutcome, Option<(String, Vec<String>)>), AccountError> {
        let (server, urls, fp) = self.base_urls_and_fp()?;
        let (host_name, _) = crate::sysinfo::host_identity();
        let mut body = serde_json::json!({
            "username": username.trim(),
            "password": password,
            "clientType": "desktop",
            "clientName": host_name,
        });
        if let Some(l) = lang.as_deref().map(str::trim).filter(|s| !s.is_empty())
            && let Some(obj) = body.as_object_mut()
        {
            obj.insert("lang".into(), serde_json::Value::String(l.to_string()));
        }
        let raw: serde_json::Value = self.client.request_json(
            &urls,
            fp,
            Method::POST,
            "/api/auth/login",
            None,
            None,
            Some(&body),
        )?;
        if raw
            .get("requiresEmailVerification")
            .and_then(|v| v.as_bool())
            == Some(true)
        {
            let challenge: LoginChallenge = serde_json::from_value(raw).map_err(|e| {
                AccountError::new("decode_error", format!("invalid login challenge JSON: {e}"))
            })?;
            return Ok((LoginOutcome::Challenge(challenge), None));
        }
        let resp: LoginResponse = serde_json::from_value(raw).map_err(|e| {
            AccountError::new("decode_error", format!("invalid login response JSON: {e}"))
        })?;
        let (state, server_out, entries) = self.finish_auth_session(server, resp)?;
        Ok((LoginOutcome::SignedIn(state), Some((server_out, entries))))
    }

    pub fn verify_login_email(
        &self,
        challenge_token: String,
        code: String,
        email: Option<String>,
    ) -> Result<(AccountState, String, Vec<String>), AccountError> {
        let (server, urls, fp) = self.base_urls_and_fp()?;
        let mut body = serde_json::json!({
            "challengeToken": challenge_token.trim(),
            "code": code.trim(),
        });
        if let Some(em) = email.as_deref().map(str::trim).filter(|s| !s.is_empty())
            && let Some(obj) = body.as_object_mut()
        {
            obj.insert("email".into(), serde_json::Value::String(em.to_string()));
        }
        let resp: LoginResponse = self.client.request_json(
            &urls,
            fp,
            Method::POST,
            "/api/auth/login/verify",
            None,
            None,
            Some(&body),
        )?;
        self.finish_auth_session(server, resp)
    }

    pub fn send_email_code(
        &self,
        purpose: String,
        email: Option<String>,
        challenge_token: Option<String>,
        lang: Option<String>,
    ) -> Result<SendEmailCodeResult, AccountError> {
        let (_server, urls, fp) = self.base_urls_and_fp()?;
        let mut body = serde_json::json!({
            "purpose": purpose.trim(),
        });
        if let Some(obj) = body.as_object_mut() {
            if let Some(em) = email.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert("email".into(), serde_json::Value::String(em.to_string()));
            }
            if let Some(tok) = challenge_token
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                obj.insert(
                    "challengeToken".into(),
                    serde_json::Value::String(tok.to_string()),
                );
            }
            if let Some(l) = lang.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert("lang".into(), serde_json::Value::String(l.to_string()));
            }
        }
        Ok(self.client.request_json(
            &urls,
            fp,
            Method::POST,
            "/api/auth/email/send-code",
            None,
            None,
            Some(&body),
        )?)
    }

    pub fn confirm_password_reset(
        &self,
        email: String,
        code: String,
        new_password: String,
    ) -> Result<(), AccountError> {
        let (_server, urls, fp) = self.base_urls_and_fp()?;
        let body = serde_json::json!({
            "email": email.trim(),
            "code": code.trim(),
            "newPassword": new_password,
        });
        let _: serde_json::Value = self.client.request_json(
            &urls,
            fp,
            Method::POST,
            "/api/auth/password-reset/confirm",
            None,
            None,
            Some(&body),
        )?;
        Ok(())
    }

    pub fn register_password(
        &self,
        username: String,
        password: String,
        display_name: Option<String>,
        invite_code: Option<String>,
        email: Option<String>,
        email_code: Option<String>,
    ) -> Result<(AccountState, String, Vec<String>), AccountError> {
        let (server, urls, fp) = self.base_urls_and_fp()?;
        let (host_name, _) = crate::sysinfo::host_identity();
        let mut body = serde_json::json!({
            "username": username.trim(),
            "password": password,
            "clientType": "desktop",
            "clientName": host_name,
        });
        if let Some(obj) = body.as_object_mut() {
            if let Some(name) = display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                obj.insert(
                    "displayName".into(),
                    serde_json::Value::String(name.to_string()),
                );
            }
            if let Some(code) = invite_code
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                obj.insert(
                    "inviteCode".into(),
                    serde_json::Value::String(code.to_string()),
                );
            }
            if let Some(em) = email.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert("email".into(), serde_json::Value::String(em.to_string()));
            }
            if let Some(code) = email_code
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
        let resp: LoginResponse = self.client.request_json(
            &urls,
            fp,
            Method::POST,
            "/api/auth/register",
            None,
            None,
            Some(&body),
        )?;
        self.finish_auth_session(server, resp)
    }

    pub fn complete_setup(
        &self,
        username: String,
        password: String,
        display_name: Option<String>,
    ) -> Result<(AccountState, String, Vec<String>), AccountError> {
        let (server, urls, fp) = self.base_urls_and_fp()?;
        let mut body = serde_json::json!({
            "username": username.trim(),
            "password": password,
        });
        if let Some(obj) = body.as_object_mut()
            && let Some(name) = display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            obj.insert(
                "displayName".into(),
                serde_json::Value::String(name.to_string()),
            );
        }
        let resp: LoginResponse = self.client.request_json(
            &urls,
            fp,
            Method::POST,
            "/api/setup",
            None,
            None,
            Some(&body),
        )?;
        self.finish_auth_session(server, resp)
    }

    pub fn start_browser_login(&self) -> Result<BrowserLoginStart, AccountError> {
        let (server, urls, fp) = self.base_urls_and_fp()?;
        let (host_name, _) = crate::sysinfo::host_identity();
        let body = serde_json::json!({ "clientName": host_name });
        let ticket: TicketResponse = self.client.request_json(
            &urls,
            fp,
            Method::POST,
            "/api/auth/ticket",
            None,
            None,
            Some(&body),
        )?;
        let base = resolve_api_url(
            self.inner.lock().unwrap().advertised_api_url.as_deref(),
            &server,
        )?;
        let login_url = format!("{base}/login?ticketId={}", ticket.ticket_id);
        update::open_external_url(&login_url)
            .map_err(|e| AccountError::new("open_browser_failed", format!("{e:#}")))?;
        {
            let mut g = self.inner.lock().unwrap();
            if g.server == server {
                g.pending_ticket = Some(PendingTicket {
                    server,
                    ticket_id: ticket.ticket_id.clone(),
                    poll_secret: ticket.poll_secret,
                });
            }
        }
        self.emit_changed();
        Ok(BrowserLoginStart {
            ticket_id: ticket.ticket_id,
            expires_in_secs: ticket.expires_in_secs,
        })
    }

    pub fn poll_browser_login(
        &self,
    ) -> Result<(BrowserLoginPoll, Option<(String, Vec<String>)>), AccountError> {
        let ticket = self
            .inner
            .lock()
            .unwrap()
            .pending_ticket
            .clone()
            .ok_or_else(|| AccountError::new("no_pending_ticket", "no pending browser login"))?;
        let (server, urls, fp) = self.base_urls_and_fp()?;
        if ticket.server != server {
            self.cancel_browser_login();
            return Err(AccountError::new(
                "ticket_expired",
                "server changed during browser login",
            ));
        }
        let path = format!("/api/auth/ticket/{}", ticket.ticket_id);
        match self.client.request_json::<PollTicketResponse>(
            &urls,
            fp,
            Method::GET,
            &path,
            None,
            Some(("x-poll-secret", &ticket.poll_secret)),
            None,
        ) {
            Ok(resp) => {
                if resp.status == "approved" {
                    let (Some(token), Some(user)) = (resp.token, resp.user) else {
                        self.cancel_browser_login();
                        return Err(AccountError::new(
                            "decode_error",
                            "approved ticket response missing token or user",
                        ));
                    };
                    let advertised = self.inner.lock().unwrap().advertised_api_url.clone();
                    let auth = AccountAuth {
                        server: server.clone(),
                        api_url: advertised,
                        token,
                        user_id: user.id,
                        username: user.username,
                        display_name: user.display_name,
                        role: user.role,
                    };
                    let entries = self.prepare_session_update(&server, Some(&auth))?;
                    self.apply_session(&server, Some(auth));
                    return Ok((
                        BrowserLoginPoll {
                            status: "approved".into(),
                            state: Some(self.state()),
                        },
                        Some((server, entries)),
                    ));
                }
                Ok((
                    BrowserLoginPoll {
                        status: resp.status,
                        state: None,
                    },
                    None,
                ))
            }
            Err(HttpCallError::Status { status: 404, err }) => {
                self.cancel_browser_login();
                Err(err)
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn cancel_browser_login(&self) {
        let cleared = {
            let mut g = self.inner.lock().unwrap();
            g.pending_ticket.take().is_some()
        };
        if cleared {
            self.emit_changed();
        }
    }

    pub fn logout(&self) -> Result<(AccountState, String, Vec<String>), AccountError> {
        let (server, advertised, token) = {
            let mut g = self.inner.lock().unwrap();
            g.pending_ticket = None;
            let token = g.session.as_ref().map(|s| s.token.clone());
            let server = g.server.clone();
            let advertised = g.advertised_api_url.clone();
            (server, advertised, token)
        };
        let urls_res = candidate_api_urls(advertised.as_deref(), &server);
        if let (Ok(urls), Some(tok)) = (urls_res, token) {
            let fp = config::current_server_fingerprint();
            let _ = self.client.request_raw(
                &urls,
                fp,
                Method::POST,
                "/api/auth/logout",
                Some(&tok),
                None,
                None,
            );
        }
        let entries = self.prepare_session_update(&server, None)?;
        self.apply_session(&server, None);
        Ok((self.state(), server, entries))
    }

    pub fn open_portal(&self) -> Result<(), AccountError> {
        let g = self.inner.lock().unwrap();
        let url = resolve_api_url(g.advertised_api_url.as_deref(), &g.server)?;
        drop(g);
        update::open_external_url(&format!("{url}/"))
            .map_err(|e| AccountError::new("open_browser_failed", format!("{e:#}")))
    }

    pub fn bind_host(
        &self,
        alias: Option<String>,
        code: Option<u32>,
        host_key: Option<String>,
    ) -> Result<(OwnedDevice, config::HostBinding), AccountError> {
        let (server, urls, fp, token) = self.auth_context()?;
        let (hostname, os) = crate::sysinfo::host_identity();
        let body = serde_json::json!({
            "hostname": hostname,
            "os": os,
            "alias": alias,
            "hostKey": host_key,
            "code": code,
        });
        let resp: BindDeviceResponse = self.client.request_json(
            &urls,
            fp,
            Method::POST,
            "/api/devices/bind",
            Some(&token),
            None,
            Some(&body),
        )?;
        let (user_id, username) = {
            let g = self.inner.lock().unwrap();
            let s = g
                .session
                .as_ref()
                .ok_or_else(|| AccountError::new("unauthorized", "not signed in"))?;
            (s.user_id.clone(), s.username.clone())
        };
        let binding = config::HostBinding {
            server,
            device_id: resp.device.id.clone(),
            device_token: resp.device_token,
            user_id,
            username,
        };
        Ok((resp.device, binding))
    }

    pub fn list_devices(&self) -> Result<CloudDevicesSnapshot, AccountError> {
        let (_server, urls, fp, token) = self.auth_context()?;
        self.client
            .request_json(
                &urls,
                fp,
                Method::GET,
                "/api/devices",
                Some(&token),
                None,
                None,
            )
            .map_err(Into::into)
    }

    pub fn update_owned(
        &self,
        id: &str,
        patch: UpdateDevicePatch,
    ) -> Result<OwnedDevice, AccountError> {
        let (_server, urls, fp, token) = self.auth_context()?;
        let body = serde_json::to_value(patch)
            .map_err(|e| AccountError::new("encode_error", e.to_string()))?;
        let path = format!("/api/devices/owned/{id}");
        let res: DeviceWrapper = self
            .client
            .request_json(
                &urls,
                fp,
                Method::PATCH,
                &path,
                Some(&token),
                None,
                Some(&body),
            )
            .map_err(AccountError::from)?;
        Ok(res.device)
    }

    pub fn unbind_owned(&self, id: &str) -> Result<String, AccountError> {
        let (server, urls, fp, token) = self.auth_context()?;
        let path = format!("/api/devices/owned/{id}");
        let _ = self
            .client
            .request_raw(&urls, fp, Method::DELETE, &path, Some(&token), None, None)
            .map_err(AccountError::from)?;
        Ok(server)
    }

    pub fn upsert_saved(&self, input: UpsertSavedDeviceInput) -> Result<SavedDevice, AccountError> {
        let (_server, urls, fp, token) = self.auth_context()?;
        let body = serde_json::to_value(input)
            .map_err(|e| AccountError::new("encode_error", e.to_string()))?;
        let res: SavedWrapper = self
            .client
            .request_json(
                &urls,
                fp,
                Method::POST,
                "/api/devices/saved",
                Some(&token),
                None,
                Some(&body),
            )
            .map_err(AccountError::from)?;
        Ok(res.device)
    }

    pub fn update_saved(
        &self,
        id: &str,
        patch: UpdateDevicePatch,
    ) -> Result<SavedDevice, AccountError> {
        let (_server, urls, fp, token) = self.auth_context()?;
        let body = serde_json::to_value(patch)
            .map_err(|e| AccountError::new("encode_error", e.to_string()))?;
        let path = format!("/api/devices/saved/{id}");
        let res: SavedWrapper = self
            .client
            .request_json(
                &urls,
                fp,
                Method::PATCH,
                &path,
                Some(&token),
                None,
                Some(&body),
            )
            .map_err(AccountError::from)?;
        Ok(res.device)
    }

    pub fn delete_saved(&self, id: &str) -> Result<(), AccountError> {
        let (_server, urls, fp, token) = self.auth_context()?;
        let path = format!("/api/devices/saved/{id}");
        let _ = self
            .client
            .request_raw(&urls, fp, Method::DELETE, &path, Some(&token), None, None)
            .map_err(AccountError::from)?;
        Ok(())
    }

    pub fn create_group(
        &self,
        name: String,
        sort_order: Option<i64>,
    ) -> Result<DeviceGroup, AccountError> {
        let (_server, urls, fp, token) = self.auth_context()?;
        let body = serde_json::json!({ "name": name, "sortOrder": sort_order });
        let res: GroupWrapper = self
            .client
            .request_json(
                &urls,
                fp,
                Method::POST,
                "/api/devices/groups",
                Some(&token),
                None,
                Some(&body),
            )
            .map_err(AccountError::from)?;
        Ok(res.group)
    }

    pub fn update_group(
        &self,
        id: &str,
        name: Option<String>,
        sort_order: Option<i64>,
    ) -> Result<DeviceGroup, AccountError> {
        let (_server, urls, fp, token) = self.auth_context()?;
        let body = serde_json::json!({ "name": name, "sortOrder": sort_order });
        let path = format!("/api/devices/groups/{id}");
        let res: GroupWrapper = self
            .client
            .request_json(
                &urls,
                fp,
                Method::PATCH,
                &path,
                Some(&token),
                None,
                Some(&body),
            )
            .map_err(AccountError::from)?;
        Ok(res.group)
    }

    pub fn delete_group(&self, id: &str) -> Result<(), AccountError> {
        let (_server, urls, fp, token) = self.auth_context()?;
        let path = format!("/api/devices/groups/{id}");
        let _ = self
            .client
            .request_raw(&urls, fp, Method::DELETE, &path, Some(&token), None, None)
            .map_err(AccountError::from)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_api_url_prefers_advertised_and_builds_fallback() {
        assert_eq!(
            resolve_api_url(
                Some("https://portal.example.com/"),
                "relay.example.com:4433"
            )
            .unwrap(),
            "https://portal.example.com"
        );
        assert_eq!(
            resolve_api_url(None, "relay.example.com:4433").unwrap(),
            "https://relay.example.com:8091"
        );
        assert_eq!(
            resolve_api_url(Some("invalid-url"), "[::1]:4433").unwrap(),
            "https://[::1]:8091"
        );
        assert_eq!(
            candidate_api_urls(None, "127.0.0.1:4433").unwrap(),
            vec![
                "https://127.0.0.1:8091".to_string(),
                "http://127.0.0.1:8091".to_string(),
            ]
        );
        assert_eq!(
            candidate_api_urls(None, "relay.example.com:4433").unwrap(),
            vec!["https://relay.example.com:8091".to_string()]
        );
    }

    #[test]
    fn pinned_verifier_accepts_matching_sha256_and_rejects_mismatch() {
        let cert_bytes = b"dummy-der-certificate-for-test";
        let expected: [u8; 32] = Sha256::digest(cert_bytes).into();
        let verifier = PinnedVerifier::new(expected);
        let cert = CertificateDer::from(cert_bytes.as_slice());
        let name = ServerName::try_from("localhost").unwrap();
        let now = UnixTime::now();

        assert!(
            verifier
                .verify_server_cert(&cert, &[], &name, &[], now)
                .is_ok()
        );

        let wrong = CertificateDer::from(b"tampered-der-cert".as_slice());
        assert!(
            verifier
                .verify_server_cert(&wrong, &[], &name, &[], now)
                .is_err()
        );
    }
}
