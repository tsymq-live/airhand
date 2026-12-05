//! 移动端账号与云端设备 RPC：共用于 Android（JNI）与 iOS（C ABI）。
//!
//! * 根据当前信令服务器地址 / 下发的 `apiUrl` 解析 HTTP(S) 控制面基址（支持本地回环 `http://` 回退）；
//! * HTTPS 默认使用公开根证书校验，遇到自签名证书且已配置或记住服务器 SHA-256 指纹时自动回退到指纹固定校验；
//! * 统一入口 [`call`] 接收 JSON 字符串并返回 `{"ok": ...}` 或 `{"err": {"code", "message"}}`。

use std::convert::TryInto;
use std::fmt;
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Duration;

use airhand_link::net::parse_fingerprint;
use airhand_link::secure::{Identity, unhex32};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ALL_VERSIONS, ClientConfig, ClientConnection, StreamOwned};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use ureq::http::Method;
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, Either, LazyBuffers, NextTimeout, TcpConnector,
    Transport, TransportAdapter,
};
use ureq::{Agent, Error as UreqError};

use crate::ctl::Learned;
use crate::hex;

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

fn deserialize_double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountCall {
    pub server: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub trust: Option<Learned>,
    #[serde(default)]
    pub api_url: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(flatten)]
    pub op: AccountOp,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AccountOp {
    ResolveApiUrl,
    PublicKey {
        identity: String,
    },
    ServerInfo,
    Me,
    LoginPassword {
        username: String,
        password: String,
        #[serde(default)]
        client_type: Option<String>,
        #[serde(default)]
        client_name: Option<String>,
        #[serde(default)]
        lang: Option<String>,
    },
    SendEmailCode {
        purpose: String,
        #[serde(default)]
        email: Option<String>,
        #[serde(default)]
        challenge_token: Option<String>,
        #[serde(default)]
        lang: Option<String>,
    },
    VerifyLoginEmail {
        challenge_token: String,
        code: String,
        #[serde(default)]
        email: Option<String>,
    },
    ConfirmPasswordReset {
        email: String,
        code: String,
        new_password: String,
    },
    RegisterPassword {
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
        #[serde(default)]
        client_type: Option<String>,
        #[serde(default)]
        client_name: Option<String>,
    },
    CompleteSetup {
        username: String,
        password: String,
        #[serde(default)]
        display_name: Option<String>,
    },
    StartBrowserLogin {
        #[serde(default)]
        client_name: Option<String>,
    },
    PollBrowserLogin {
        ticket_id: String,
        poll_secret: String,
    },
    Logout,
    BindHost {
        hostname: String,
        os: String,
        #[serde(default)]
        alias: Option<String>,
        #[serde(default)]
        code: Option<u32>,
        #[serde(default)]
        host_key: Option<String>,
        #[serde(default)]
        identity: Option<String>,
    },
    ListDevices,
    UpdateOwned {
        id: String,
        #[serde(default)]
        alias: Option<String>,
        #[serde(default, deserialize_with = "deserialize_double_option")]
        group_id: Option<Option<String>>,
        #[serde(default)]
        prefs: Option<serde_json::Value>,
    },
    UnbindOwned {
        id: String,
    },
    UpsertSaved {
        #[serde(default)]
        group_id: Option<String>,
        code: u32,
        #[serde(default)]
        alias: String,
        #[serde(default)]
        host_name: String,
        #[serde(default)]
        host_os: String,
        #[serde(default)]
        host_key: String,
        #[serde(default)]
        resume_token: Option<Vec<u8>>,
        #[serde(default)]
        prefs: Option<serde_json::Value>,
    },
    UpdateSaved {
        id: String,
        #[serde(default)]
        alias: Option<String>,
        #[serde(default, deserialize_with = "deserialize_double_option")]
        group_id: Option<Option<String>>,
        #[serde(default)]
        prefs: Option<serde_json::Value>,
    },
    DeleteSaved {
        id: String,
    },
    CreateGroup {
        name: String,
        #[serde(default)]
        sort_order: Option<i64>,
    },
    UpdateGroup {
        id: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        sort_order: Option<i64>,
    },
    DeleteGroup {
        id: String,
    },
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
    let (host, _) = extract_relay_host(relay_server).ok_or_else(|| {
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

fn effective_fingerprint(req: &AccountCall) -> Option<[u8; 32]> {
    if !req.fingerprint.trim().is_empty() {
        return parse_fingerprint(&req.fingerprint).ok().flatten();
    }
    let learned = req.trust.as_ref()?;
    if learned.server.trim() != req.server.trim() {
        return None;
    }
    parse_fingerprint(&learned.fp).ok().flatten()
}

fn validate_id(id: &str) -> Result<&str, AccountError> {
    let s = id.trim();
    if s.is_empty()
        || s.contains('/')
        || s.contains('\\')
        || s.contains('?')
        || s.contains('#')
        || s.contains("..")
        || s.chars().any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        return Err(AccountError::new("bad_request", "invalid identifier"));
    }
    Ok(s)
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
}

impl fmt::Debug for PinnedRustlsConnector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PinnedRustlsConnector").finish()
    }
}

impl PinnedRustlsConnector {
    fn new(expected: [u8; 32]) -> Self {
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

// ───────────────────────────── HTTP 调用与 RPC 分发 ─────────────────────────────

#[derive(Deserialize)]
struct ServerApiErrorBody {
    #[serde(default)]
    error: String,
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MeResponse {
    user: AccountUser,
}

#[derive(Deserialize, Serialize)]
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

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PollTicketResponse {
    status: String,
    token: Option<String>,
    user: Option<AccountUser>,
}

#[derive(Deserialize, Serialize)]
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

fn base_config() -> ureq::config::Config {
    Agent::config_builder()
        .https_only(false)
        .http_status_as_error(false)
        .timeout_global(Some(HTTP_TIMEOUT))
        .build()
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
    base_urls: &[String],
    fp: Option<[u8; 32]>,
    method: Method,
    path: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<&serde_json::Value>,
) -> Result<(u16, Vec<u8>), AccountError> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let default_agent = Agent::new_with_config(base_config());
    let body_bytes = match body {
        Some(v) => Some(
            serde_json::to_vec(v).map_err(|e| AccountError::new("encode_error", e.to_string()))?,
        ),
        None => None,
    };
    let mut last_err: Option<AccountError> = None;
    for base in base_urls {
        let url = format!("{}{path}", base.trim_end_matches('/'));
        let res = match call_once(
            &default_agent,
            &url,
            &method,
            token,
            extra_header,
            body_bytes.as_deref(),
        ) {
            Ok(r) => Ok(r),
            Err(UreqError::Tls(_)) if fp.is_some() => {
                let connector =
                    TcpConnector::default().chain(PinnedRustlsConnector::new(fp.unwrap()));
                let pinned =
                    Agent::with_parts(base_config(), connector, DefaultResolver::default());
                call_once(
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
                let bytes = resp
                    .body_mut()
                    .read_to_vec()
                    .map_err(|e| AccountError::new("network_error", e.to_string()))?;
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
                    return Err(AccountError::new(code, message));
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
    Err(last_err.unwrap_or_else(|| AccountError::new("network_error", "request failed")))
}

fn request_json<R: DeserializeOwned>(
    base_urls: &[String],
    fp: Option<[u8; 32]>,
    method: Method,
    path: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<&serde_json::Value>,
) -> Result<R, AccountError> {
    let (_status, bytes) = request_raw(base_urls, fp, method, path, token, extra_header, body)?;
    let payload = if bytes.is_empty() {
        b"{}".as_slice()
    } else {
        bytes.as_slice()
    };
    serde_json::from_slice(payload)
        .map_err(|e| AccountError::new("decode_error", format!("invalid server JSON: {e}")))
}

fn require_token(token: Option<&str>) -> Result<&str, AccountError> {
    token
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AccountError::new("unauthorized", "not signed in"))
}

fn build_patch_body(
    alias: Option<String>,
    group_id: Option<Option<String>>,
    prefs: Option<serde_json::Value>,
) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    if let Some(a) = alias {
        map.insert("alias".into(), serde_json::Value::String(a));
    }
    if let Some(g) = group_id {
        map.insert(
            "groupId".into(),
            g.map(serde_json::Value::String)
                .unwrap_or(serde_json::Value::Null),
        );
    }
    if let Some(p) = prefs {
        map.insert("prefs".into(), p);
    }
    serde_json::Value::Object(map)
}

fn dispatch(req: AccountCall) -> Result<serde_json::Value, AccountError> {
    let fp = effective_fingerprint(&req);
    let AccountCall {
        server,
        api_url,
        token,
        op,
        ..
    } = req;
    let advertised = api_url.as_deref();
    let urls = || candidate_api_urls(advertised, &server);

    match op {
        AccountOp::ResolveApiUrl => {
            let url = resolve_api_url(advertised, &server)?;
            Ok(serde_json::json!({ "url": url }))
        }
        AccountOp::PublicKey { identity } => {
            let key = unhex32(&identity).ok_or_else(|| {
                AccountError::new("invalid_identity", "identity must be 64 hex chars")
            })?;
            let id = Identity::from_private(key);
            Ok(serde_json::json!({ "hostKey": hex(id.public()) }))
        }
        AccountOp::ServerInfo => {
            let urls = urls()?;
            let info: ServerAuthInfo =
                request_json(&urls, fp, Method::GET, "/api/health", None, None, None)?;
            Ok(serde_json::to_value(info).unwrap())
        }
        AccountOp::Me => {
            let tok = require_token(token.as_deref())?;
            let urls = urls()?;
            let me: MeResponse = request_json(
                &urls,
                fp,
                Method::GET,
                "/api/auth/me",
                Some(tok),
                None,
                None,
            )?;
            Ok(serde_json::json!({ "user": me.user }))
        }
        AccountOp::LoginPassword {
            username,
            password,
            client_type,
            client_name,
            lang,
        } => {
            let urls = urls()?;
            let mut body = serde_json::json!({
                "username": username.trim(),
                "password": password,
                "clientType": client_type.unwrap_or_else(|| "mobile".into()),
                "clientName": client_name.unwrap_or_default(),
            });
            if let Some(l) = lang.as_deref().map(str::trim).filter(|s| !s.is_empty())
                && let Some(obj) = body.as_object_mut()
            {
                obj.insert("lang".into(), serde_json::Value::String(l.into()));
            }
            let raw: serde_json::Value = request_json(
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
                    AccountError::new(
                        "decode_error",
                        format!("invalid login challenge JSON: {e}"),
                    )
                })?;
                return Ok(serde_json::to_value(challenge).unwrap());
            }
            let resp: LoginResponse = serde_json::from_value(raw).map_err(|e| {
                AccountError::new("decode_error", format!("invalid login response JSON: {e}"))
            })?;
            Ok(serde_json::to_value(resp).unwrap())
        }
        AccountOp::SendEmailCode {
            purpose,
            email,
            challenge_token,
            lang,
        } => {
            let urls = urls()?;
            let mut body = serde_json::json!({
                "purpose": purpose.trim(),
            });
            if let Some(obj) = body.as_object_mut() {
                if let Some(em) = email.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    obj.insert("email".into(), serde_json::Value::String(em.into()));
                }
                if let Some(tok) = challenge_token
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    obj.insert("challengeToken".into(), serde_json::Value::String(tok.into()));
                }
                if let Some(l) = lang.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    obj.insert("lang".into(), serde_json::Value::String(l.into()));
                }
            }
            let resp: SendEmailCodeResult = request_json(
                &urls,
                fp,
                Method::POST,
                "/api/auth/email/send-code",
                None,
                None,
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp).unwrap())
        }
        AccountOp::VerifyLoginEmail {
            challenge_token,
            code,
            email,
        } => {
            let urls = urls()?;
            let mut body = serde_json::json!({
                "challengeToken": challenge_token.trim(),
                "code": code.trim(),
            });
            if let Some(em) = email.as_deref().map(str::trim).filter(|s| !s.is_empty())
                && let Some(obj) = body.as_object_mut()
            {
                obj.insert("email".into(), serde_json::Value::String(em.into()));
            }
            let resp: LoginResponse = request_json(
                &urls,
                fp,
                Method::POST,
                "/api/auth/login/verify",
                None,
                None,
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp).unwrap())
        }
        AccountOp::ConfirmPasswordReset {
            email,
            code,
            new_password,
        } => {
            let urls = urls()?;
            let body = serde_json::json!({
                "email": email.trim(),
                "code": code.trim(),
                "newPassword": new_password,
            });
            let resp: serde_json::Value = request_json(
                &urls,
                fp,
                Method::POST,
                "/api/auth/password-reset/confirm",
                None,
                None,
                Some(&body),
            )?;
            Ok(resp)
        }
        AccountOp::RegisterPassword {
            username,
            password,
            display_name,
            invite_code,
            email,
            email_code,
            client_type,
            client_name,
        } => {
            let urls = urls()?;
            let mut body = serde_json::json!({
                "username": username.trim(),
                "password": password,
                "clientType": client_type.unwrap_or_else(|| "mobile".into()),
                "clientName": client_name.unwrap_or_default(),
            });
            if let Some(obj) = body.as_object_mut() {
                if let Some(name) = display_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    obj.insert("displayName".into(), serde_json::Value::String(name.into()));
                }
                if let Some(code) = invite_code
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    obj.insert("inviteCode".into(), serde_json::Value::String(code.into()));
                }
                if let Some(em) = email.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    obj.insert("email".into(), serde_json::Value::String(em.into()));
                }
                if let Some(code) = email_code
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    obj.insert("emailCode".into(), serde_json::Value::String(code.into()));
                }
            }
            let resp: LoginResponse = request_json(
                &urls,
                fp,
                Method::POST,
                "/api/auth/register",
                None,
                None,
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp).unwrap())
        }
        AccountOp::CompleteSetup {
            username,
            password,
            display_name,
        } => {
            let urls = urls()?;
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
                obj.insert("displayName".into(), serde_json::Value::String(name.into()));
            }
            let resp: LoginResponse = request_json(
                &urls,
                fp,
                Method::POST,
                "/api/setup",
                None,
                None,
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp).unwrap())
        }
        AccountOp::StartBrowserLogin { client_name } => {
            let urls = urls()?;
            let body = serde_json::json!({
                "clientName": client_name.unwrap_or_default(),
            });
            let ticket: TicketResponse = request_json(
                &urls,
                fp,
                Method::POST,
                "/api/auth/ticket",
                None,
                None,
                Some(&body),
            )?;
            let base = resolve_api_url(advertised, &server)?;
            let login_url = format!("{base}/login?ticketId={}", ticket.ticket_id);
            Ok(serde_json::json!({
                "ticketId": ticket.ticket_id,
                "pollSecret": ticket.poll_secret,
                "expiresInSecs": ticket.expires_in_secs,
                "loginUrl": login_url,
            }))
        }
        AccountOp::PollBrowserLogin {
            ticket_id,
            poll_secret,
        } => {
            let tid = validate_id(&ticket_id)?;
            let urls = urls()?;
            let path = format!("/api/auth/ticket/{tid}");
            let resp: PollTicketResponse = request_json(
                &urls,
                fp,
                Method::GET,
                &path,
                None,
                Some(("x-poll-secret", &poll_secret)),
                None,
            )?;
            Ok(serde_json::to_value(resp).unwrap())
        }
        AccountOp::Logout => {
            if let (Some(tok), Ok(urls)) = (
                token.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                urls(),
            ) {
                let _ = request_raw(
                    &urls,
                    fp,
                    Method::POST,
                    "/api/auth/logout",
                    Some(tok),
                    None,
                    None,
                );
            }
            Ok(serde_json::Value::Null)
        }
        AccountOp::BindHost {
            hostname,
            os,
            alias,
            code,
            host_key,
            identity,
        } => {
            let tok = require_token(token.as_deref())?;
            let urls = urls()?;
            let resolved_key = match host_key
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                Some(k) => k,
                None => {
                    let priv_hex = identity.ok_or_else(|| {
                        AccountError::new("invalid_identity", "hostKey or identity required")
                    })?;
                    let key = unhex32(&priv_hex).ok_or_else(|| {
                        AccountError::new("invalid_identity", "identity must be 64 hex chars")
                    })?;
                    hex(Identity::from_private(key).public())
                }
            };
            let body = serde_json::json!({
                "hostname": hostname,
                "os": os,
                "alias": alias,
                "code": code,
                "hostKey": resolved_key,
            });
            let resp: BindDeviceResponse = request_json(
                &urls,
                fp,
                Method::POST,
                "/api/devices/bind",
                Some(tok),
                None,
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp).unwrap())
        }
        AccountOp::ListDevices => {
            let tok = require_token(token.as_deref())?;
            let urls = urls()?;
            let snap: CloudDevicesSnapshot = request_json(
                &urls,
                fp,
                Method::GET,
                "/api/devices",
                Some(tok),
                None,
                None,
            )?;
            Ok(serde_json::to_value(snap).unwrap())
        }
        AccountOp::UpdateOwned {
            id,
            alias,
            group_id,
            prefs,
        } => {
            let tok = require_token(token.as_deref())?;
            let id = validate_id(&id)?;
            let urls = urls()?;
            let body = build_patch_body(alias, group_id, prefs);
            let path = format!("/api/devices/owned/{id}");
            let resp: DeviceWrapper = request_json(
                &urls,
                fp,
                Method::PATCH,
                &path,
                Some(tok),
                None,
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp.device).unwrap())
        }
        AccountOp::UnbindOwned { id } => {
            let tok = require_token(token.as_deref())?;
            let id = validate_id(&id)?;
            let urls = urls()?;
            let path = format!("/api/devices/owned/{id}");
            let _ = request_raw(&urls, fp, Method::DELETE, &path, Some(tok), None, None)?;
            Ok(serde_json::Value::Null)
        }
        AccountOp::UpsertSaved {
            group_id,
            code,
            alias,
            host_name,
            host_os,
            host_key,
            resume_token,
            prefs,
        } => {
            let tok = require_token(token.as_deref())?;
            let urls = urls()?;
            let mut body = serde_json::json!({
                "code": code,
                "alias": alias,
                "hostName": host_name,
                "hostOs": host_os,
                "hostKey": host_key,
            });
            if let Some(g) = group_id {
                body["groupId"] = serde_json::Value::String(g);
            }
            if let Some(r) = resume_token {
                body["resumeToken"] = serde_json::to_value(r).unwrap();
            }
            if let Some(p) = prefs {
                body["prefs"] = p;
            }
            let resp: SavedWrapper = request_json(
                &urls,
                fp,
                Method::POST,
                "/api/devices/saved",
                Some(tok),
                None,
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp.device).unwrap())
        }
        AccountOp::UpdateSaved {
            id,
            alias,
            group_id,
            prefs,
        } => {
            let tok = require_token(token.as_deref())?;
            let id = validate_id(&id)?;
            let urls = urls()?;
            let body = build_patch_body(alias, group_id, prefs);
            let path = format!("/api/devices/saved/{id}");
            let resp: SavedWrapper = request_json(
                &urls,
                fp,
                Method::PATCH,
                &path,
                Some(tok),
                None,
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp.device).unwrap())
        }
        AccountOp::DeleteSaved { id } => {
            let tok = require_token(token.as_deref())?;
            let id = validate_id(&id)?;
            let urls = urls()?;
            let path = format!("/api/devices/saved/{id}");
            let _ = request_raw(&urls, fp, Method::DELETE, &path, Some(tok), None, None)?;
            Ok(serde_json::Value::Null)
        }
        AccountOp::CreateGroup { name, sort_order } => {
            let tok = require_token(token.as_deref())?;
            let urls = urls()?;
            let body = serde_json::json!({ "name": name, "sortOrder": sort_order });
            let resp: GroupWrapper = request_json(
                &urls,
                fp,
                Method::POST,
                "/api/devices/groups",
                Some(tok),
                None,
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp.group).unwrap())
        }
        AccountOp::UpdateGroup {
            id,
            name,
            sort_order,
        } => {
            let tok = require_token(token.as_deref())?;
            let id = validate_id(&id)?;
            let urls = urls()?;
            let body = serde_json::json!({ "name": name, "sortOrder": sort_order });
            let path = format!("/api/devices/groups/{id}");
            let resp: GroupWrapper = request_json(
                &urls,
                fp,
                Method::PATCH,
                &path,
                Some(tok),
                None,
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp.group).unwrap())
        }
        AccountOp::DeleteGroup { id } => {
            let tok = require_token(token.as_deref())?;
            let id = validate_id(&id)?;
            let urls = urls()?;
            let path = format!("/api/devices/groups/{id}");
            let _ = request_raw(&urls, fp, Method::DELETE, &path, Some(tok), None, None)?;
            Ok(serde_json::Value::Null)
        }
    }
}

/// 移动端统一账号 HTTP RPC 入口：返回 `{"ok": ...}` 或 `{"err": {"code": "...", "message": "..."}}`。
pub fn call(req_json: &str) -> String {
    let req: AccountCall = match serde_json::from_str(req_json) {
        Ok(r) => r,
        Err(e) => {
            return serde_json::json!({
                "err": AccountError::new("bad_request", format!("bad account request: {e}"))
            })
            .to_string();
        }
    };
    match dispatch(req) {
        Ok(ok) => serde_json::json!({ "ok": ok }).to_string(),
        Err(err) => serde_json::json!({ "err": err }).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    #[test]
    fn resolve_api_url_and_loopback_fallback() {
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
    fn public_key_and_double_option_patch_parse() {
        let id = Identity::generate();
        let req = serde_json::json!({
            "server": "127.0.0.1:4433",
            "op": "publicKey",
            "identity": hex(id.private()),
        });
        let res: serde_json::Value = serde_json::from_str(&call(&req.to_string())).unwrap();
        assert_eq!(res["ok"]["hostKey"], hex(id.public()));

        let patch_clear: AccountCall = serde_json::from_str(
            r#"{"server":"127.0.0.1:4433","op":"updateOwned","id":"dev1","groupId":null}"#,
        )
        .unwrap();
        let AccountOp::UpdateOwned { group_id, .. } = patch_clear.op else {
            panic!("wrong op");
        };
        assert_eq!(group_id, Some(None));
        assert_eq!(
            build_patch_body(None, group_id, None),
            serde_json::json!({ "groupId": null })
        );

        let patch_omit: AccountCall = serde_json::from_str(
            r#"{"server":"127.0.0.1:4433","op":"updateOwned","id":"dev1","alias":"Phone"}"#,
        )
        .unwrap();
        let AccountOp::UpdateOwned {
            alias, group_id, ..
        } = patch_omit.op
        else {
            panic!("wrong op");
        };
        assert_eq!(group_id, None);
        assert_eq!(
            build_patch_body(alias, group_id, None),
            serde_json::json!({ "alias": "Phone" })
        );
    }

    #[test]
    fn pinned_verifier_accepts_matching_sha256_and_rejects_mismatch() {
        let der = CertificateDer::from(b"airhand-mobile-test-cert".to_vec());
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
    fn mock_http_roundtrip_covers_login_bind_devices_and_ticket() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = std::thread::spawn(move || {
            for _ in 0..6 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                reader.read_line(&mut req_line).unwrap();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    reader.read_exact(&mut body).unwrap();
                }
                let payload = if req_line.starts_with("POST /api/auth/login ") {
                    serde_json::json!({
                        "user": { "id": "u1", "username": "alice", "displayName": "Alice", "email": "", "role": "user" },
                        "sessionToken": "ahs_mobile"
                    })
                    .to_string()
                } else if req_line.starts_with("GET /api/auth/me ") {
                    serde_json::json!({
                        "user": { "id": "u1", "username": "alice", "displayName": "Alice", "email": "", "role": "user" }
                    })
                    .to_string()
                } else if req_line.starts_with("POST /api/devices/bind ") {
                    let req_body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(req_body["hostKey"].as_str().unwrap().len(), 64);
                    serde_json::json!({
                        "deviceToken": "ahd_mobile",
                        "device": {
                            "id": "dev-1",
                            "userId": "u1",
                            "ownerUsername": "alice",
                            "hostname": "Pixel",
                            "os": "Android 15",
                            "alias": "My Phone",
                            "hostKey": req_body["hostKey"]
                        }
                    })
                    .to_string()
                } else if req_line.starts_with("GET /api/devices ") {
                    serde_json::json!({
                        "ownedDevices": [],
                        "savedDevices": [],
                        "groups": [{ "id": "g1", "name": "Mobile" }]
                    })
                    .to_string()
                } else if req_line.starts_with("POST /api/auth/ticket ") {
                    serde_json::json!({
                        "ticketId": "t1",
                        "pollSecret": "sec1",
                        "expiresInSecs": 300
                    })
                    .to_string()
                } else if req_line.starts_with("GET /api/auth/ticket/t1 ") {
                    serde_json::json!({
                        "status": "approved",
                        "token": "ahs_ticket",
                        "user": { "id": "u1", "username": "alice", "displayName": "Alice", "email": "", "role": "user" }
                    })
                    .to_string()
                } else {
                    "{}".into()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let api_url = format!("http://{addr}");
        let login: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": api_url,
                "op": "loginPassword",
                "username": "alice",
                "password": "secret",
                "clientType": "android",
                "clientName": "Pixel"
            })
            .to_string(),
        ))
        .unwrap();
        let token = login["ok"]["sessionToken"].as_str().unwrap().to_string();

        let me: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": api_url,
                "token": token,
                "op": "me"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(me["ok"]["user"]["username"], "alice");

        let id = Identity::generate();
        let bind: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": api_url,
                "token": token,
                "op": "bindHost",
                "hostname": "Pixel",
                "os": "Android 15",
                "alias": "My Phone",
                "identity": hex(id.private())
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(bind["ok"]["deviceToken"], "ahd_mobile");
        assert_eq!(bind["ok"]["device"]["hostKey"], hex(id.public()));

        let devs: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": api_url,
                "token": token,
                "op": "listDevices"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(devs["ok"]["groups"][0]["name"], "Mobile");

        let started: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": api_url,
                "op": "startBrowserLogin",
                "clientName": "Pixel"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(
            started["ok"]["loginUrl"],
            format!("{api_url}/login?ticketId=t1")
        );

        let polled: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": api_url,
                "op": "pollBrowserLogin",
                "ticketId": "t1",
                "pollSecret": "sec1"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(polled["ok"]["status"], "approved");
        assert_eq!(polled["ok"]["token"], "ahs_ticket");

        srv.join().unwrap();
    }

    #[test]
    fn mock_http_roundtrip_covers_register_and_setup() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                reader.read_line(&mut req_line).unwrap();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    reader.read_exact(&mut body).unwrap();
                }
                let req_body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                let payload = if req_line.starts_with("POST /api/auth/register ") {
                    assert_eq!(req_body["username"], "bob");
                    assert_eq!(req_body["password"], "secret1234");
                    assert_eq!(req_body["displayName"], "Bob");
                    assert_eq!(req_body["inviteCode"], "INV-123");
                    assert_eq!(req_body["clientType"], "android");
                    assert_eq!(req_body["clientName"], "Pixel");
                    serde_json::json!({
                        "user": { "id": "u2", "username": "bob", "displayName": "Bob", "email": "", "role": "user" },
                        "sessionToken": "ahs_reg_mobile"
                    })
                    .to_string()
                } else if req_line.starts_with("POST /api/setup ") {
                    assert_eq!(req_body["username"], "admin");
                    assert_eq!(req_body["password"], "admin1234");
                    assert_eq!(req_body["displayName"], "Owner");
                    serde_json::json!({
                        "user": { "id": "u0", "username": "admin", "displayName": "Owner", "email": "", "role": "admin" },
                        "sessionToken": "ahs_setup_mobile"
                    })
                    .to_string()
                } else {
                    panic!("unexpected request line: {req_line}");
                };
                let resp = format!(
                    "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let api_url = format!("http://{addr}");
        let reg: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": api_url,
                "op": "registerPassword",
                "username": "bob",
                "password": "secret1234",
                "displayName": "Bob",
                "inviteCode": "INV-123",
                "clientType": "android",
                "clientName": "Pixel"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(reg["ok"]["sessionToken"], "ahs_reg_mobile");
        assert_eq!(reg["ok"]["user"]["username"], "bob");

        let setup: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": api_url,
                "op": "completeSetup",
                "username": "admin",
                "password": "admin1234",
                "displayName": "Owner"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(setup["ok"]["sessionToken"], "ahs_setup_mobile");
        assert_eq!(setup["ok"]["user"]["role"], "admin");

        srv.join().unwrap();
    }

    #[test]
    fn mock_http_roundtrip_covers_email_verification_and_reset() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = std::thread::spawn(move || {
            for _ in 0..5 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                reader.read_line(&mut req_line).unwrap();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    reader.read_exact(&mut body).unwrap();
                }
                let req_body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                let payload = if req_line.starts_with("POST /api/auth/email/send-code ") {
                    assert_eq!(req_body["purpose"], "register");
                    assert_eq!(req_body["email"], "m@example.com");
                    assert_eq!(req_body["lang"], "zh");
                    serde_json::json!({ "ok": true, "expiresInSecs": 600, "cooldownSecs": 60 })
                        .to_string()
                } else if req_line.starts_with("POST /api/auth/register ") {
                    assert_eq!(req_body["email"], "m@example.com");
                    assert_eq!(req_body["emailCode"], "123456");
                    serde_json::json!({
                        "user": { "id": "u3", "username": "mia", "displayName": "Mia", "email": "m@example.com", "emailVerified": true, "role": "user" },
                        "sessionToken": "ahs_reg_email"
                    })
                    .to_string()
                } else if req_line.starts_with("POST /api/auth/login ") {
                    assert_eq!(req_body["lang"], "en");
                    serde_json::json!({
                        "requiresEmailVerification": true,
                        "challengeToken": "chal_mob",
                        "maskedEmail": "m***@example.com",
                        "needsEmailBinding": false,
                        "expiresInSecs": 600,
                        "cooldownSecs": 60
                    })
                    .to_string()
                } else if req_line.starts_with("POST /api/auth/login/verify ") {
                    assert_eq!(req_body["challengeToken"], "chal_mob");
                    assert_eq!(req_body["code"], "654321");
                    serde_json::json!({
                        "user": { "id": "u3", "username": "mia", "displayName": "Mia", "email": "m@example.com", "emailVerified": true, "role": "user" },
                        "sessionToken": "ahs_login_email"
                    })
                    .to_string()
                } else if req_line.starts_with("POST /api/auth/password-reset/confirm ") {
                    assert_eq!(req_body["email"], "m@example.com");
                    assert_eq!(req_body["code"], "111222");
                    assert_eq!(req_body["newPassword"], "newpass1234");
                    serde_json::json!({ "ok": true }).to_string()
                } else {
                    panic!("unexpected request line: {req_line}");
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let api_url = format!("http://{addr}");
        let sent: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": api_url,
                "op": "sendEmailCode",
                "purpose": "register",
                "email": "m@example.com",
                "lang": "zh"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(sent["ok"]["ok"], true);
        assert_eq!(sent["ok"]["cooldownSecs"], 60);

        let reg: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": api_url,
                "op": "registerPassword",
                "username": "mia",
                "password": "password123",
                "email": "m@example.com",
                "emailCode": "123456"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(reg["ok"]["sessionToken"], "ahs_reg_email");
        assert_eq!(reg["ok"]["user"]["emailVerified"], true);

        let chal: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": api_url,
                "op": "loginPassword",
                "username": "mia",
                "password": "password123",
                "lang": "en"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(chal["ok"]["requiresEmailVerification"], true);
        assert_eq!(chal["ok"]["challengeToken"], "chal_mob");

        let ver: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": api_url,
                "op": "verifyLoginEmail",
                "challengeToken": "chal_mob",
                "code": "654321"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(ver["ok"]["sessionToken"], "ahs_login_email");

        let rst: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": api_url,
                "op": "confirmPasswordReset",
                "email": "m@example.com",
                "code": "111222",
                "newPassword": "newpass1234"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(rst["ok"]["ok"], true);

        srv.join().unwrap();
    }
}
