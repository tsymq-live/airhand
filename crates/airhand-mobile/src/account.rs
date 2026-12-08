use std::collections::HashMap;
use std::fmt;
use std::io::{Read, Write};
use std::sync::Arc;

pub use airhand_link::account::{
    AccountError, AccountUser, DeviceGroup, EmailAuthStatus, LoginChallenge, OAuthProviders,
    SendEmailCodeResult, ServerAuthInfo, resolve_api_url,
};
use airhand_link::account::{
    BindDeviceResponse as SharedBindDeviceResponse, DeviceWrapper as SharedDeviceWrapper,
    GroupWrapper, HTTP_TIMEOUT, LoginResponse, MeResponse, PollTicketResponse,
    SavedWrapper as SharedSavedWrapper, ServerApiErrorBody, TicketResponse, TlsTrust,
    candidate_api_urls, deserialize_double_option, error_from_status, looks_like_api_response,
    pinned_tls_config, tofu_tls_config, url_matches_relay_host, validate_path_segment as validate_id,
};
use airhand_link::net::{format_fingerprint, parse_fingerprint};
use airhand_link::secure::{Identity, unhex32};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use tracing::warn;
use ureq::http::Method;
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, Either, LazyBuffers, NextTimeout, TcpConnector,
    Transport, TransportAdapter,
};
use ureq::{Agent, Error as UreqError};

const MAX_HTTP_BODY: u64 = 4 * 1024 * 1024;

use crate::ctl::Learned;
use crate::hex;

pub type OwnedDevice = airhand_link::account::OwnedDevice<serde_json::Value>;
pub type SavedDevice = airhand_link::account::SavedDevice<serde_json::Value>;
pub type CloudDevicesSnapshot = airhand_link::account::CloudDevicesSnapshot<serde_json::Value>;
type BindDeviceResponse = SharedBindDeviceResponse<serde_json::Value>;
type DeviceWrapper = SharedDeviceWrapper<serde_json::Value>;
type SavedWrapper = SharedSavedWrapper<serde_json::Value>;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountCall {
    pub server: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub trust: Option<Learned>,
    #[serde(default)]
    pub trusts: HashMap<String, String>,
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
        machine_id: Option<String>,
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

fn effective_tls_trust(req: &AccountCall) -> Result<TlsTrust, AccountError> {
    if !req.fingerprint.trim().is_empty() {
        return match parse_fingerprint(&req.fingerprint) {
            Ok(Some(fp)) => Ok(TlsTrust::Pinned(fp)),
            Ok(None) => Ok(TlsTrust::FirstUse),
            Err(e) => Err(AccountError::new("tls_error", format!("{e:#}"))),
        };
    }
    let server = req.server.trim();
    if let Some(learned) = req.trust.as_ref()
        && learned.server.trim().eq_ignore_ascii_case(server)
        && !learned.fp.trim().is_empty()
    {
        return match parse_fingerprint(&learned.fp) {
            Ok(Some(fp)) => Ok(TlsTrust::Pinned(fp)),
            Ok(None) => Ok(TlsTrust::FirstUse),
            Err(e) => Err(AccountError::new("tls_error", format!("{e:#}"))),
        };
    }
    if let Some(fp_str) = req.trusts.get(server).or_else(|| {
        req.trusts
            .iter()
            .find(|(k, _)| k.trim().eq_ignore_ascii_case(server))
            .map(|(_, v)| v)
    }) && !fp_str.trim().is_empty()
    {
        return match parse_fingerprint(fp_str) {
            Ok(Some(fp)) => Ok(TlsTrust::Pinned(fp)),
            Ok(None) => Ok(TlsTrust::FirstUse),
            Err(e) => Err(AccountError::new("tls_error", format!("{e:#}"))),
        };
    }
    Ok(TlsTrust::FirstUse)
}

fn is_ureq_tls_error(err: &UreqError) -> bool {
    match err {
        UreqError::Tls(_) | UreqError::Rustls(_) => true,
        UreqError::Io(e) => e
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<rustls::Error>())
            .is_some(),
        _ => false,
    }
}

fn is_ureq_cert_error(err: &UreqError) -> bool {
    match err {
        UreqError::Rustls(rustls::Error::InvalidCertificate(_)) => true,
        UreqError::Io(e) => matches!(
            e.get_ref()
                .and_then(|inner| inner.downcast_ref::<rustls::Error>()),
            Some(rustls::Error::InvalidCertificate(_))
        ),
        _ => false,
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
    fn new(config: Arc<ClientConfig>, target_host: String, target_port: u16) -> Self {
        Self {
            config,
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
        if !host.eq_ignore_ascii_case(&self.target_host) || port != self.target_port {
            return Err(UreqError::Tls("unexpected target host/port for pinned TLS"));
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

fn base_config() -> ureq::config::Config {
    Agent::config_builder()
        .https_only(false)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(HTTP_TIMEOUT))
        .build()
}

fn build_custom_agent(
    tls_config: Arc<ClientConfig>,
    target_url: &str,
) -> Result<Agent, AccountError> {
    let uri: ureq::http::Uri = target_url
        .parse()
        .map_err(|e| AccountError::new("invalid_url", format!("{e}")))?;
    if !uri
        .scheme_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("https"))
    {
        return Err(AccountError::new(
            "invalid_url",
            "pinned TLS requires https URL",
        ));
    }
    let authority = uri
        .authority()
        .ok_or_else(|| AccountError::new("invalid_url", "missing URI authority"))?;
    let target_host = authority
        .host()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let target_port = authority.port_u16().unwrap_or(443);
    let connector = ()
        .chain(TcpConnector::default())
        .chain(PinnedRustlsConnector::new(
            tls_config,
            target_host,
            target_port,
        ));
    Ok(Agent::with_parts(
        base_config(),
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

fn is_valid_http_base(raw: &str) -> bool {
    let url = raw.trim();
    if url.is_empty()
        || url.contains(['?', '#', '\\'])
        || url.chars().any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        return false;
    }
    let Ok(uri) = url.parse::<ureq::http::Uri>() else {
        return false;
    };
    let Some(scheme) = uri.scheme_str() else {
        return false;
    };
    let Some(authority) = uri.authority() else {
        return false;
    };
    if authority.as_str().contains('@') || authority.port_u16() == Some(0) {
        return false;
    }
    let host = authority
        .host()
        .trim_start_matches('[')
        .trim_end_matches(']');
    if host.is_empty() {
        return false;
    }
    if scheme.eq_ignore_ascii_case("https") {
        true
    } else if scheme.eq_ignore_ascii_case("http") {
        host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.to_canonical().is_loopback())
    } else {
        false
    }
}

fn read_checked_response(
    mut resp: ureq::http::Response<ureq::Body>,
) -> Result<(u16, Vec<u8>, Option<ServerApiErrorBody>), AccountError> {
    let status = resp.status().as_u16();
    if (300..400).contains(&status) {
        return Err(AccountError::new(
            "redirect_blocked",
            format!("unexpected HTTP redirect {status}"),
        ));
    }
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(MAX_HTTP_BODY)
        .read_to_vec()
        .map_err(|e| AccountError::new("network_error", e.to_string()))?;
    let parsed = if status >= 400 {
        serde_json::from_slice::<ServerApiErrorBody>(&bytes).ok()
    } else {
        None
    };
    Ok((status, bytes, parsed))
}

#[allow(clippy::too_many_arguments)]
fn request_raw(
    relay_server: &str,
    base_urls: &[String],
    trust: TlsTrust,
    learned_fp: &mut Option<[u8; 32]>,
    method: Method,
    path: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<&serde_json::Value>,
) -> Result<(u16, Vec<u8>), AccountError> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let default_agent = Agent::new_with_config(base_config());
    request_raw_with_agent(
        &default_agent,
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
}

#[allow(clippy::too_many_arguments)]
fn request_raw_with_agent(
    default_agent: &Agent,
    relay_server: &str,
    base_urls: &[String],
    trust: TlsTrust,
    learned_fp: &mut Option<[u8; 32]>,
    method: Method,
    path: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<&serde_json::Value>,
) -> Result<(u16, Vec<u8>), AccountError> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let body_bytes = match body {
        Some(v) => Some(
            serde_json::to_vec(v).map_err(|e| AccountError::new("encode_error", e.to_string()))?,
        ),
        None => None,
    };
    let mut last_err: Option<AccountError> = None;
    for base in base_urls {
        if !is_valid_http_base(base) {
            last_err = Some(AccountError::new("bad_request", "invalid API base URL"));
            continue;
        }
        let base_trimmed = base.trim().trim_end_matches('/');
        let url = format!("{base_trimmed}{path}");
        let is_https = url
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"));

        let mut tls_detail: Option<String> = None;
        let res = if !is_https {
            call_once(
                default_agent,
                &url,
                &method,
                token,
                extra_header,
                body_bytes.as_deref(),
            )
        } else {
            match trust {
                TlsTrust::Pinned(fp) => {
                    if url_matches_relay_host(&url, relay_server) {
                        match call_once(
                            default_agent,
                            &url,
                            &method,
                            token,
                            extra_header,
                            body_bytes.as_deref(),
                        ) {
                            Ok(r) => Ok(r),
                            Err(ca_err) if is_ureq_cert_error(&ca_err) => {
                                let custom = build_custom_agent(pinned_tls_config(fp), &url)?;
                                match call_once(
                                    &custom,
                                    &url,
                                    &method,
                                    token,
                                    extra_header,
                                    body_bytes.as_deref(),
                                ) {
                                    Ok(r) => Ok(r),
                                    Err(pin_err) => {
                                        if is_ureq_tls_error(&pin_err) {
                                            warn!(
                                                url = %url,
                                                ca_error = %ca_err,
                                                pin_error = %pin_err,
                                                "HTTPS TLS verification failed for both WebPKI CA roots and pinned relay certificate"
                                            );
                                            tls_detail = Some(format!("{pin_err} (CA: {ca_err})"));
                                        }
                                        Err(pin_err)
                                    }
                                }
                            }
                            Err(e) => Err(e),
                        }
                    } else {
                        call_once(
                            default_agent,
                            &url,
                            &method,
                            token,
                            extra_header,
                            body_bytes.as_deref(),
                        )
                    }
                }
                TlsTrust::FirstUse => {
                    match call_once(
                        default_agent,
                        &url,
                        &method,
                        token,
                        extra_header,
                        body_bytes.as_deref(),
                    ) {
                        Ok(r) => Ok(r),
                        Err(e) if is_ureq_cert_error(&e) => {
                            if !url_matches_relay_host(&url, relay_server) {
                                Err(e)
                            } else {
                                let probe_url = format!("{base_trimmed}/api/health");
                                let (cfg, seen) = tofu_tls_config();
                                let tofu_agent = build_custom_agent(cfg, &probe_url)?;
                                match call_once(
                                    &tofu_agent,
                                    &probe_url,
                                    &Method::GET,
                                    None,
                                    None,
                                    None,
                                ) {
                                    Ok(probe_resp) => {
                                        let (probe_status, probe_bytes, probe_parsed) =
                                            read_checked_response(probe_resp)?;
                                        let api_ok = looks_like_api_response(
                                            probe_status,
                                            &probe_bytes,
                                            probe_parsed.as_ref(),
                                        );
                                        let fp_opt =
                                            *seen.lock().unwrap_or_else(|err| err.into_inner());
                                        if let Some(fp) = fp_opt
                                            && api_ok
                                        {
                                            *learned_fp = Some(fp);
                                            if method == Method::GET
                                                && path == "/api/health"
                                                && token.is_none()
                                                && extra_header.is_none()
                                                && body_bytes.is_none()
                                            {
                                                if probe_status >= 400 {
                                                    return Err(error_from_status(
                                                        probe_status,
                                                        probe_parsed.as_ref(),
                                                    ));
                                                }
                                                return Ok((probe_status, probe_bytes));
                                            }
                                            let pinned = build_custom_agent(
                                                pinned_tls_config(fp),
                                                &url,
                                            )?;
                                            call_once(
                                                &pinned,
                                                &url,
                                                &method,
                                                token,
                                                extra_header,
                                                body_bytes.as_deref(),
                                            )
                                        } else {
                                            last_err = Some(AccountError::new(
                                                "tls_error",
                                                "untrusted server did not return a valid API response",
                                            ));
                                            continue;
                                        }
                                    }
                                    Err(probe_err) => Err(probe_err),
                                }
                            }
                        }
                        Err(e) => Err(e),
                    }
                }
            }
        };
        match res {
            Ok(resp) => {
                let (status, bytes, parsed) = read_checked_response(resp)?;
                if status >= 400 {
                    return Err(error_from_status(status, parsed.as_ref()));
                }
                return Ok((status, bytes));
            }
            Err(e) if is_ureq_tls_error(&e) => {
                last_err = Some(AccountError::new(
                    "tls_error",
                    tls_detail.unwrap_or_else(|| e.to_string()),
                ));
            }
            Err(e) => {
                last_err = Some(AccountError::new("network_error", e.to_string()));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| AccountError::new("network_error", "request failed")))
}

#[allow(clippy::too_many_arguments)]
fn request_json<R: DeserializeOwned>(
    relay_server: &str,
    base_urls: &[String],
    trust: TlsTrust,
    learned_fp: &mut Option<[u8; 32]>,
    method: Method,
    path: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<&serde_json::Value>,
) -> Result<R, AccountError> {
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
    )?;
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

fn put_nonempty(body: &mut serde_json::Value, fields: &[(&str, Option<&str>)]) {
    if let Some(obj) = body.as_object_mut() {
        for &(k, v) in fields {
            if let Some(s) = v.map(str::trim).filter(|s| !s.is_empty()) {
                obj.insert(k.into(), serde_json::Value::String(s.to_string()));
            }
        }
    }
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

#[allow(clippy::too_many_arguments)]
fn authed_json<R: DeserializeOwned>(
    relay_server: &str,
    urls: &[String],
    trust: TlsTrust,
    learned_fp: &mut Option<[u8; 32]>,
    tok: &str,
    method: Method,
    path: &str,
    body: Option<&serde_json::Value>,
) -> Result<R, AccountError> {
    request_json(
        relay_server,
        urls,
        trust,
        learned_fp,
        method,
        path,
        Some(tok),
        None,
        body,
    )
}

#[allow(clippy::too_many_arguments)]
fn authed_delete_id(
    relay_server: &str,
    urls: &[String],
    trust: TlsTrust,
    learned_fp: &mut Option<[u8; 32]>,
    tok: &str,
    prefix: &str,
    id: &str,
) -> Result<serde_json::Value, AccountError> {
    let id = validate_id(id)?;
    let _ = request_raw(
        relay_server,
        urls,
        trust,
        learned_fp,
        Method::DELETE,
        &format!("{prefix}{id}"),
        Some(tok),
        None,
        None,
    )?;
    Ok(serde_json::Value::Null)
}

fn dispatch_inner(
    req: AccountCall,
    learned_fp: &mut Option<[u8; 32]>,
) -> Result<serde_json::Value, AccountError> {
    let trust = effective_tls_trust(&req)?;
    let AccountCall {
        server,
        api_url,
        token,
        op,
        ..
    } = req;
    let advertised = api_url.as_deref();
    let urls = || candidate_api_urls(advertised, &server);
    let tok = || require_token(token.as_deref());

    match op {
        AccountOp::ResolveApiUrl => {
            Ok(serde_json::json!({ "url": resolve_api_url(advertised, &server)? }))
        }
        AccountOp::PublicKey { identity } => {
            let key = unhex32(&identity).ok_or_else(|| {
                AccountError::new("invalid_identity", "identity must be 64 hex chars")
            })?;
            Ok(serde_json::json!({ "hostKey": hex(Identity::from_private(key).public()) }))
        }
        AccountOp::ServerInfo => {
            let info: ServerAuthInfo = request_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
                Method::GET,
                "/api/health",
                None,
                None,
                None,
            )?;
            Ok(serde_json::to_value(info).unwrap())
        }
        AccountOp::Me => {
            let me: MeResponse = authed_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
                tok()?,
                Method::GET,
                "/api/auth/me",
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
            let mut body = serde_json::json!({
                "username": username.trim(),
                "password": password,
                "clientType": client_type.unwrap_or_else(|| "mobile".into()),
                "clientName": client_name.unwrap_or_default(),
            });
            put_nonempty(&mut body, &[("lang", lang.as_deref())]);
            let raw: serde_json::Value = request_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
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
            let mut body = serde_json::json!({ "purpose": purpose.trim() });
            put_nonempty(
                &mut body,
                &[
                    ("email", email.as_deref()),
                    ("challengeToken", challenge_token.as_deref()),
                    ("lang", lang.as_deref()),
                ],
            );
            let resp: SendEmailCodeResult = request_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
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
            let mut body = serde_json::json!({
                "challengeToken": challenge_token.trim(),
                "code": code.trim(),
            });
            put_nonempty(&mut body, &[("email", email.as_deref())]);
            let resp: LoginResponse = request_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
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
            let body = serde_json::json!({
                "email": email.trim(),
                "code": code.trim(),
                "newPassword": new_password,
            });
            request_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
                Method::POST,
                "/api/auth/password-reset/confirm",
                None,
                None,
                Some(&body),
            )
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
            let mut body = serde_json::json!({
                "username": username.trim(),
                "password": password,
                "clientType": client_type.unwrap_or_else(|| "mobile".into()),
                "clientName": client_name.unwrap_or_default(),
            });
            put_nonempty(
                &mut body,
                &[
                    ("displayName", display_name.as_deref()),
                    ("inviteCode", invite_code.as_deref()),
                    ("email", email.as_deref()),
                    ("emailCode", email_code.as_deref()),
                ],
            );
            let resp: LoginResponse = request_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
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
            let mut body = serde_json::json!({
                "username": username.trim(),
                "password": password,
            });
            put_nonempty(&mut body, &[("displayName", display_name.as_deref())]);
            let resp: LoginResponse = request_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
                Method::POST,
                "/api/setup",
                None,
                None,
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp).unwrap())
        }
        AccountOp::StartBrowserLogin { client_name } => {
            let body = serde_json::json!({ "clientName": client_name.unwrap_or_default() });
            let ticket: TicketResponse = request_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
                Method::POST,
                "/api/auth/ticket",
                None,
                None,
                Some(&body),
            )?;
            let base = resolve_api_url(advertised, &server)?;
            if !is_valid_http_base(&base) {
                return Err(AccountError::new("bad_request", "invalid API URL"));
            }
            let tid = validate_id(&ticket.ticket_id)?;
            Ok(serde_json::json!({
                "ticketId": tid,
                "pollSecret": ticket.poll_secret,
                "expiresInSecs": ticket.expires_in_secs,
                "loginUrl": format!("{base}/manage/login?ticketId={tid}"),
            }))
        }
        AccountOp::PollBrowserLogin {
            ticket_id,
            poll_secret,
        } => {
            let tid = validate_id(&ticket_id)?;
            let resp: PollTicketResponse = request_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
                Method::GET,
                &format!("/api/auth/ticket/{tid}"),
                None,
                Some(("x-poll-secret", &poll_secret)),
                None,
            )?;
            Ok(serde_json::to_value(resp).unwrap())
        }
        AccountOp::Logout => {
            if let (Some(t), Ok(u)) = (
                token.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                urls(),
            ) {
                let _ = request_raw(
                    &server,
                    &u,
                    trust,
                    learned_fp,
                    Method::POST,
                    "/api/auth/logout",
                    Some(t),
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
            machine_id,
            identity,
        } => {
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
                "machineId": machine_id,
            });
            let resp: BindDeviceResponse = authed_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
                tok()?,
                Method::POST,
                "/api/devices/bind",
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp).unwrap())
        }
        AccountOp::ListDevices => {
            let snap: CloudDevicesSnapshot = authed_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
                tok()?,
                Method::GET,
                "/api/devices",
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
            let id = validate_id(&id)?;
            let body = build_patch_body(alias, group_id, prefs);
            let resp: DeviceWrapper = authed_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
                tok()?,
                Method::PATCH,
                &format!("/api/devices/owned/{id}"),
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp.device).unwrap())
        }
        AccountOp::UnbindOwned { id } => {
            authed_delete_id(
                &server,
                &urls()?,
                trust,
                learned_fp,
                tok()?,
                "/api/devices/owned/",
                &id,
            )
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
            let resp: SavedWrapper = authed_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
                tok()?,
                Method::POST,
                "/api/devices/saved",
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
            let id = validate_id(&id)?;
            let body = build_patch_body(alias, group_id, prefs);
            let resp: SavedWrapper = authed_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
                tok()?,
                Method::PATCH,
                &format!("/api/devices/saved/{id}"),
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp.device).unwrap())
        }
        AccountOp::DeleteSaved { id } => {
            authed_delete_id(
                &server,
                &urls()?,
                trust,
                learned_fp,
                tok()?,
                "/api/devices/saved/",
                &id,
            )
        }
        AccountOp::CreateGroup { name, sort_order } => {
            let body = serde_json::json!({ "name": name, "sortOrder": sort_order });
            let resp: GroupWrapper = authed_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
                tok()?,
                Method::POST,
                "/api/devices/groups",
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp.group).unwrap())
        }
        AccountOp::UpdateGroup {
            id,
            name,
            sort_order,
        } => {
            let id = validate_id(&id)?;
            let body = serde_json::json!({ "name": name, "sortOrder": sort_order });
            let resp: GroupWrapper = authed_json(
                &server,
                &urls()?,
                trust,
                learned_fp,
                tok()?,
                Method::PATCH,
                &format!("/api/devices/groups/{id}"),
                Some(&body),
            )?;
            Ok(serde_json::to_value(resp.group).unwrap())
        }
        AccountOp::DeleteGroup { id } => {
            authed_delete_id(
                &server,
                &urls()?,
                trust,
                learned_fp,
                tok()?,
                "/api/devices/groups/",
                &id,
            )
        }
    }
}

type DispatchOutcome = (
    Result<serde_json::Value, AccountError>,
    Option<(String, [u8; 32])>,
);

fn dispatch(req: AccountCall) -> DispatchOutcome {
    let server_key = req.server.trim().to_string();
    let mut learned_fp: Option<[u8; 32]> = None;
    let res = dispatch_inner(req, &mut learned_fp);
    let learned = learned_fp.map(|fp| (server_key, fp));
    (res, learned)
}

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
    let (res, learned) = dispatch(req);
    let mut obj = match res {
        Ok(ok) => serde_json::json!({ "ok": ok }),
        Err(err) => serde_json::json!({ "err": err }),
    };
    if let Some((srv, fp)) = learned {
        obj["learnedTrust"] = serde_json::json!({
            "server": srv,
            "fp": format_fingerprint(&fp),
        });
    }
    obj.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_link::account::PinnedVerifier;
    use rustls::client::danger::ServerCertVerifier;
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use sha2::{Digest, Sha256};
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
                    assert_eq!(req_body["machineId"], "m-test-1");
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
                "machineId": "m-test-1",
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
            format!("{api_url}/manage/login?ticketId=t1")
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

    #[test]
    fn self_signed_https_pinned_mismatch_and_tofu_flows() {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use std::sync::atomic::{AtomicBool, Ordering};

        let _ = rustls::crypto::ring::default_provider().install_default();
        let ck = rcgen::generate_simple_self_signed(vec!["airhand".into(), "localhost".into()])
            .unwrap();
        let der = CertificateDer::from(ck.cert.der().to_vec());
        let fp: [u8; 32] = Sha256::digest(der.as_ref()).into();
        let fp_hex = format_fingerprint(&fp);
        let key = PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der()).into();
        let srv_cfg = Arc::new(
            rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![der], key)
                .unwrap(),
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let srv = std::thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                let Ok((sock, _)) = listener.accept() else {
                    break;
                };
                if stop_srv.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(conn) = rustls::ServerConnection::new(Arc::clone(&srv_cfg)) else {
                    continue;
                };
                let mut stream = rustls::StreamOwned::new(conn, sock);
                let mut buf = [0u8; 2048];
                if stream.read(&mut buf).is_err() {
                    continue;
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
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
        struct StopGuard(Arc<AtomicBool>, std::net::SocketAddr, Option<std::thread::JoinHandle<()>>);
        impl Drop for StopGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
                let _ = std::net::TcpStream::connect(self.1);
                if let Some(h) = self.2.take() {
                    let _ = h.join();
                }
            }
        }
        let _guard = StopGuard(stop, addr, Some(srv));

        let api_url = format!("https://{addr}");

        // 1. Pinned fingerprint matches -> succeeds
        let pinned_ok: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "fingerprint": fp_hex,
                "apiUrl": api_url,
                "op": "serverInfo"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(pinned_ok["ok"]["registrationMode"], "admin_only");
        assert!(pinned_ok.get("learnedTrust").is_none());

        // 2. Learned trust matches -> succeeds
        let trust_ok: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "trust": { "server": "127.0.0.1:4433", "fp": fp_hex },
                "apiUrl": api_url,
                "op": "serverInfo"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(trust_ok["ok"]["registrationMode"], "admin_only");

        // 3. Mismatched fingerprint -> tls_error
        let wrong_fp = "00".repeat(32);
        let pinned_bad: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "fingerprint": wrong_fp,
                "apiUrl": api_url,
                "op": "serverInfo"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(pinned_bad["err"]["code"], "tls_error");

        // 4. Mismatched learned trust -> tls_error
        let trust_bad: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "trust": { "server": "127.0.0.1:4433", "fp": wrong_fp },
                "apiUrl": api_url,
                "op": "serverInfo"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(trust_bad["err"]["code"], "tls_error");

        // 5. Empty fingerprint & no trust, same host -> TOFU succeeds and returns learnedTrust
        let tofu_ok: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": api_url,
                "op": "serverInfo"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(tofu_ok["ok"]["registrationMode"], "admin_only");
        assert_eq!(tofu_ok["learnedTrust"]["server"], "127.0.0.1:4433");
        assert_eq!(tofu_ok["learnedTrust"]["fp"], fp_hex);

        // 6. Empty fingerprint & no trust, cross-host API URL -> rejected with tls_error, no learnedTrust
        let cross_host: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "other.example.com:4433",
                "apiUrl": api_url,
                "op": "serverInfo"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(cross_host["err"]["code"], "tls_error");
        assert!(cross_host.get("learnedTrust").is_none());

        // 7. Malformed fingerprint -> fail closed with tls_error
        let malformed: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "fingerprint": "not-hex",
                "apiUrl": api_url,
                "op": "serverInfo"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(malformed["err"]["code"], "tls_error");

        // 8. Per-host trusts map matches matching server entry and rejects wrong entry
        let trusts_ok: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "trusts": { "127.0.0.1:4433": fp_hex, "other.example.com:4433": wrong_fp },
                "apiUrl": api_url,
                "op": "serverInfo"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(trusts_ok["ok"]["registrationMode"], "admin_only");

        let trusts_bad: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "trusts": { "127.0.0.1:4433": wrong_fp },
                "apiUrl": api_url,
                "op": "serverInfo"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(trusts_bad["err"]["code"], "tls_error");
    }

    #[test]
    fn redirects_are_blocked() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                let _ = stream.flush();
            }
        });
        let resp: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": format!("http://{addr}"),
                "op": "serverInfo"
            })
            .to_string(),
        ))
        .unwrap();
        srv.join().unwrap();
        assert_eq!(resp["err"]["code"], "redirect_blocked");
    }

    #[test]
    fn tofu_probes_health_before_sending_credentials() {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use std::sync::atomic::{AtomicBool, Ordering};

        let _ = rustls::crypto::ring::default_provider().install_default();
        let ck = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let der = CertificateDer::from(ck.cert.der().to_vec());
        let fp: [u8; 32] = Sha256::digest(der.as_ref()).into();
        let fp_hex = format_fingerprint(&fp);
        let key = PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der()).into();
        let srv_cfg = Arc::new(
            rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![der], key)
                .unwrap(),
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen_reqs = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen_reqs_srv = Arc::clone(&seen_reqs);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let srv = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_srv.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(sock) = stream else {
                    break;
                };
                if stop_srv.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(conn) = rustls::ServerConnection::new(Arc::clone(&srv_cfg)) else {
                    continue;
                };
                let mut stream = rustls::StreamOwned::new(conn, sock);
                let mut reader = std::io::BufReader::new(&mut stream);
                let mut head = String::new();
                let mut req_line = String::new();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    if req_line.is_empty() {
                        req_line = line.clone();
                    }
                    head.push_str(&line);
                    if line == "\r\n" {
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
                    let _ = reader.read_exact(&mut body);
                }
                if req_line.is_empty() {
                    continue;
                }
                let raw = format!("{head}{}", String::from_utf8_lossy(&body));
                seen_reqs_srv.lock().unwrap().push(raw);
                let payload = if req_line.starts_with("GET /api/health ") {
                    serde_json::json!({ "ok": true }).to_string()
                } else {
                    serde_json::json!({
                        "user": {
                            "id": "u1",
                            "username": "alice",
                            "displayName": "Alice",
                            "email": "",
                            "role": "user"
                        },
                        "sessionToken": "tok_tofu_login"
                    })
                    .to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
        struct StopGuard(Arc<AtomicBool>, std::net::SocketAddr, Option<std::thread::JoinHandle<()>>);
        impl Drop for StopGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
                let _ = std::net::TcpStream::connect(self.1);
                if let Some(h) = self.2.take() {
                    let _ = h.join();
                }
            }
        }
        let _guard = StopGuard(stop, addr, Some(srv));

        let res: serde_json::Value = serde_json::from_str(&call(
            &serde_json::json!({
                "server": "127.0.0.1:4433",
                "apiUrl": format!("https://{addr}"),
                "op": "loginPassword",
                "username": "alice",
                "password": "secret-password-value",
                "clientType": "android",
                "clientName": "Pixel"
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(res["ok"]["sessionToken"], "tok_tofu_login");
        assert_eq!(res["learnedTrust"]["fp"], fp_hex);

        let log = seen_reqs.lock().unwrap();
        assert_eq!(log.len(), 2, "expected unauthenticated probe + pinned login");
        assert!(log[0].starts_with("GET /api/health "));
        assert!(!log[0].contains("secret-password-value"));
        assert!(log[1].starts_with("POST /api/auth/login "));
        assert!(log[1].contains("secret-password-value"));
    }

    #[test]
    fn pinned_relay_accepts_ca_signed_https_and_rejects_untrusted_self_signed() {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use std::sync::atomic::{AtomicBool, Ordering};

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

        let self_signed =
            rcgen::generate_simple_self_signed(vec!["airhand".to_string()]).unwrap();
        let self_der = CertificateDer::from(self_signed.cert.der().to_vec());
        let self_fp: [u8; 32] = Sha256::digest(self_der.as_ref()).into();

        struct StopGuard(
            Arc<AtomicBool>,
            std::net::SocketAddr,
            Option<std::thread::JoinHandle<()>>,
        );
        impl Drop for StopGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
                let _ = std::net::TcpStream::connect(self.1);
                if let Some(h) = self.2.take() {
                    let _ = h.join();
                }
            }
        }

        fn spawn_https_server(
            cert: CertificateDer<'static>,
            key: PrivatePkcs8KeyDer<'static>,
        ) -> (std::net::SocketAddr, StopGuard) {
            let srv_cfg = Arc::new(
                rustls::ServerConfig::builder()
                    .with_no_client_auth()
                    .with_single_cert(vec![cert], key.into())
                    .unwrap(),
            );
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_srv = Arc::clone(&stop);
            let srv = std::thread::spawn(move || {
                while !stop_srv.load(Ordering::Relaxed) {
                    let Ok((sock, _)) = listener.accept() else {
                        break;
                    };
                    if stop_srv.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(conn) = rustls::ServerConnection::new(Arc::clone(&srv_cfg)) else {
                        continue;
                    };
                    let mut stream = rustls::StreamOwned::new(conn, sock);
                    let mut buf = [0u8; 2048];
                    if stream.read(&mut buf).is_err() {
                        continue;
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
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                }
            });
            (addr, StopGuard(stop, addr, Some(srv)))
        }

        let ca_cert = ureq::tls::Certificate::from_der(ca.der().as_ref()).to_owned();
        let test_agent = Agent::new_with_config(
            Agent::config_builder()
                .https_only(false)
                .http_status_as_error(false)
                .max_redirects(0)
                .timeout_global(Some(HTTP_TIMEOUT))
                .tls_config(
                    ureq::tls::TlsConfig::builder()
                        .root_certs(ureq::tls::RootCerts::new_with_certs(&[ca_cert]))
                        .build(),
                )
                .build(),
        );
        let unrelated_fp = [0x42u8; 32];

        // 1. CA-signed HTTPS server on same host as pinned relay -> succeeds with CA verifier
        let (ca_addr, _ca_guard) = spawn_https_server(
            leaf.der().clone(),
            PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
        );
        let ca_urls = vec![format!("https://{ca_addr}")];
        let mut learned = None;
        let ca_res = request_raw_with_agent(
            &test_agent,
            "127.0.0.1:4433",
            &ca_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
        );
        assert!(
            matches!(ca_res, Ok((200, _))),
            "expected CA-signed HTTPS request to succeed, got {ca_res:?}"
        );
        assert_eq!(learned, None);

        // 2 & 3. Self-signed HTTPS server -> succeeds when pinned fp matches, fails with tls_error otherwise
        let (self_addr, _self_guard) = spawn_https_server(
            self_der,
            PrivatePkcs8KeyDer::from(self_signed.signing_key.serialize_der()),
        );
        let self_urls = vec![format!("https://{self_addr}")];

        let mut learned = None;
        let self_ok = request_raw_with_agent(
            &test_agent,
            "127.0.0.1:4433",
            &self_urls,
            TlsTrust::Pinned(self_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
        );
        assert!(
            matches!(self_ok, Ok((200, _))),
            "expected matching self-signed HTTPS request to succeed via pin fallback, got {self_ok:?}"
        );
        assert_eq!(learned, None);

        let mut learned = None;
        let self_bad = request_raw_with_agent(
            &test_agent,
            "127.0.0.1:4433",
            &self_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
        );
        match self_bad {
            Err(err) => {
                assert_eq!(err.code, "tls_error");
                assert!(
                    err.message.contains("server certificate fingerprint mismatch"),
                    "unexpected error message: {}",
                    err.message
                );
                assert!(
                    err.message.contains("(CA:"),
                    "expected preserved CA detail in error message: {}",
                    err.message
                );
            }
            Ok(_) => panic!("expected tls_error for untrusted self-signed cert"),
        }
        assert_eq!(learned, None);
    }
}
