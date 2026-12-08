use std::fmt;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

pub use airhand_link::account::{
    AccountError, AccountSubscription, AccountUser, DeviceGroup, HTTP_TIMEOUT, LoginChallenge,
    SendEmailCodeResult, ServerAuthInfo, resolve_api_url,
};
use airhand_link::account::{
    BindDeviceResponse as SharedBindDeviceResponse, DeviceWrapper as SharedDeviceWrapper,
    GroupWrapper, LoginResponse, MeResponse, PollTicketResponse,
    SavedWrapper as SharedSavedWrapper, ServerApiErrorBody, TicketResponse, TlsTrust,
    candidate_api_urls, error_from_status, looks_like_api_response, pinned_tls_config,
    tofu_tls_config, url_matches_relay_host, validate_path_segment,
};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tokio::sync::watch;
use tracing::warn;
use ureq::http::Method;
use ureq::tls::{RootCerts, TlsConfig};
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{
    Buffers, ConnectProxyConnector, ConnectionDetails, Connector, Either, LazyBuffers,
    NextTimeout, SocksConnector, TcpConnector, Transport, TransportAdapter,
};
use ureq::{Agent, Error as UreqError};

use crate::config::{self, AccountAuth};
use crate::status::BoundAccount;
use crate::{emit_ui, update};

pub type AccountState = airhand_link::account::AccountState<BoundAccount>;
pub type BrowserLoginPoll = airhand_link::account::BrowserLoginPoll<BoundAccount>;
pub type OwnedDevice = airhand_link::account::OwnedDevice<serde_json::Value>;
pub type SavedDevice = airhand_link::account::SavedDevice<serde_json::Value>;
pub type CloudDevicesSnapshot = airhand_link::account::CloudDevicesSnapshot<serde_json::Value>;
pub type UpdateDevicePatch = airhand_link::account::UpdateDevicePatch<serde_json::Value>;
pub type UpsertSavedDeviceInput = airhand_link::account::UpsertSavedDeviceInput<serde_json::Value>;
type BindDeviceResponse = SharedBindDeviceResponse<serde_json::Value>;
type DeviceWrapper = SharedDeviceWrapper<serde_json::Value>;
type SavedWrapper = SharedSavedWrapper<serde_json::Value>;
pub type PersistedSessionUpdate = (String, Vec<String>);
pub type RefreshedAuth = (String, Option<AccountAuth>, Vec<String>);
pub type ProfileRefresh = (AccountState, Option<RefreshedAuth>);

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
#[allow(clippy::large_enum_variant)]
pub enum LoginOutcome {
    Challenge(LoginChallenge),
    SignedIn(AccountState),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserLoginStart {
    pub ticket_id: String,
    pub expires_in_secs: u64,
}

fn rustls_error_of(err: &UreqError) -> Option<&rustls::Error> {
    match err {
        UreqError::Rustls(e) => Some(e),
        UreqError::Io(e) => e.get_ref().and_then(|inner| inner.downcast_ref::<rustls::Error>()),
        _ => None,
    }
}

fn is_ureq_tls_error(err: &UreqError) -> bool {
    matches!(err, UreqError::Tls(_) | UreqError::Rustls(_)) || rustls_error_of(err).is_some()
}

fn is_ureq_cert_error(err: &UreqError) -> bool {
    matches!(
        rustls_error_of(err),
        Some(rustls::Error::InvalidCertificate(_))
    )
}

fn is_ureq_ca_fallback_error(err: &UreqError) -> bool {
    matches!(
        rustls_error_of(err),
        Some(
            rustls::Error::InvalidCertificate(_)
                | rustls::Error::FailedToGetCurrentTime
                | rustls::Error::General(_)
                | rustls::Error::Other(_)
        )
    )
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
            return Err(UreqError::Tls("unexpected TLS target host"));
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

#[derive(Debug)]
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

impl ApiClient {
    pub fn new() -> Self {
        Self
    }

    fn base_config_with_roots(
        target_url: &str,
        roots: Option<RootCerts>,
    ) -> Result<ureq::config::Config, HttpCallError> {
        let proxy = config::proxy_config()
            .to_ureq_proxy(target_url)
            .map_err(|e| HttpCallError::Other(AccountError::new("proxy_error", format!("{e:#}"))))?;
        let mut builder = Agent::config_builder()
            .https_only(false)
            .max_redirects(0)
            .http_status_as_error(false)
            .proxy(proxy)
            .timeout_global(Some(HTTP_TIMEOUT));
        if let Some(roots) = roots {
            builder = builder.tls_config(TlsConfig::builder().root_certs(roots).build());
        }
        Ok(builder.build())
    }

    fn base_config(target_url: &str) -> Result<ureq::config::Config, HttpCallError> {
        Self::base_config_with_roots(target_url, None)
    }

    fn build_default_agent_with_roots(
        target_url: &str,
        roots: RootCerts,
    ) -> Result<Agent, HttpCallError> {
        Ok(Agent::new_with_config(Self::base_config_with_roots(
            target_url,
            Some(roots),
        )?))
    }

    fn build_custom_agent(
        tls_config: Arc<ClientConfig>,
        target_url: &str,
    ) -> Result<Agent, HttpCallError> {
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
            .chain(PinnedRustlsConnector::new(
                tls_config,
                target_host,
                target_port,
            ));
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

    #[allow(clippy::too_many_arguments)]
    fn call_with_ca_roots(
        url: &str,
        method: &Method,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&[u8]>,
        primary_roots: &RootCerts,
        fallback_roots: Option<&RootCerts>,
    ) -> Result<Result<ureq::http::Response<ureq::Body>, (UreqError, String)>, HttpCallError> {
        let primary_agent = Self::build_default_agent_with_roots(url, primary_roots.clone())?;
        match Self::call_once(&primary_agent, url, method, token, extra_header, body) {
            Ok(resp) => Ok(Ok(resp)),
            Err(primary_err) => {
                let primary_msg = primary_err.to_string();
                if let Some(fb_roots) = fallback_roots
                    && is_ureq_ca_fallback_error(&primary_err)
                {
                    warn!(
                        url = %url,
                        error = %primary_err,
                        "primary CA TLS verification failed, retrying with fallback CA roots"
                    );
                    let fb_agent = Self::build_default_agent_with_roots(url, fb_roots.clone())?;
                    match Self::call_once(&fb_agent, url, method, token, extra_header, body) {
                        Ok(resp) => Ok(Ok(resp)),
                        Err(fallback_err) => {
                            let fallback_msg = fallback_err.to_string();
                            let detail = if primary_msg == fallback_msg {
                                fallback_msg
                            } else {
                                format!("platform: {primary_msg}; webpki: {fallback_msg}")
                            };
                            Ok(Err((fallback_err, detail)))
                        }
                    }
                } else {
                    Ok(Err((primary_err, primary_msg)))
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn request_raw(
        &self,
        relay_server: &str,
        base_urls: &[String],
        trust: TlsTrust,
        learned_fp: &mut Option<[u8; 32]>,
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
    ) -> Result<(u16, Vec<u8>), HttpCallError> {
        self.request_raw_with_roots(
            relay_server,
            base_urls,
            trust,
            learned_fp,
            method,
            path,
            token,
            extra_header,
            body,
            RootCerts::PlatformVerifier,
            Some(RootCerts::WebPki),
        )
    }

    #[cfg_attr(not(test), allow(dead_code))]
    #[allow(clippy::too_many_arguments)]
    fn request_raw_with_default_roots(
        &self,
        relay_server: &str,
        base_urls: &[String],
        trust: TlsTrust,
        learned_fp: &mut Option<[u8; 32]>,
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
        default_roots: RootCerts,
    ) -> Result<(u16, Vec<u8>), HttpCallError> {
        self.request_raw_with_roots(
            relay_server,
            base_urls,
            trust,
            learned_fp,
            method,
            path,
            token,
            extra_header,
            body,
            default_roots,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn request_raw_with_roots(
        &self,
        relay_server: &str,
        base_urls: &[String],
        trust: TlsTrust,
        learned_fp: &mut Option<[u8; 32]>,
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
        primary_roots: RootCerts,
        fallback_roots: Option<RootCerts>,
    ) -> Result<(u16, Vec<u8>), HttpCallError> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let body_bytes = match body {
            Some(v) => Some(serde_json::to_vec(v).map_err(|e| {
                HttpCallError::Other(AccountError::new("encode_error", e.to_string()))
            })?),
            None => None,
        };
        let mut last_err: Option<AccountError> = None;
        for base in base_urls {
            let url = format!("{}{path}", base.trim_end_matches('/'));
            if url.starts_with("http://") {
                let uri: ureq::http::Uri = url.parse().map_err(|e| {
                    HttpCallError::Other(AccountError::new("invalid_url", format!("{e}")))
                })?;
                let host = uri
                    .authority()
                    .map(|a| a.host().trim_start_matches('[').trim_end_matches(']'))
                    .unwrap_or("");
                let is_loopback = host.eq_ignore_ascii_case("localhost")
                    || host
                        .parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback());
                if !is_loopback {
                    return Err(HttpCallError::Other(AccountError::new(
                        "invalid_url",
                        "plaintext HTTP is only allowed for loopback",
                    )));
                }
            }
            let matches_relay = url_matches_relay_host(&url, relay_server);
            let res: Result<ureq::http::Response<ureq::Body>, (UreqError, Option<String>)> =
                match (trust, matches_relay) {
                    (TlsTrust::Pinned(fp), true) => {
                        match Self::call_with_ca_roots(
                            &url,
                            &method,
                            token,
                            extra_header,
                            body_bytes.as_deref(),
                            &primary_roots,
                            fallback_roots.as_ref(),
                        )? {
                            Ok(r) => Ok(r),
                            Err((ca_err, ca_detail)) if is_ureq_cert_error(&ca_err) => {
                                let custom =
                                    Self::build_custom_agent(pinned_tls_config(fp), &url)?;
                                match Self::call_once(
                                    &custom,
                                    &url,
                                    &method,
                                    token,
                                    extra_header,
                                    body_bytes.as_deref(),
                                ) {
                                    Ok(r) => Ok(r),
                                    Err(pin_err) if is_ureq_tls_error(&pin_err) => {
                                        warn!(
                                            url = %url,
                                            ca_error = %ca_detail,
                                            pin_error = %pin_err,
                                            "HTTPS TLS verification failed for both CA roots and pinned relay certificate"
                                        );
                                        let msg = format!("{pin_err} (CA: {ca_detail})");
                                        Err((pin_err, Some(msg)))
                                    }
                                    Err(pin_err) => Err((pin_err, None)),
                                }
                            }
                            Err((ca_err, ca_detail)) => {
                                let msg = is_ureq_tls_error(&ca_err).then_some(ca_detail);
                                Err((ca_err, msg))
                            }
                        }
                    }
                    (TlsTrust::Pinned(_), false) | (TlsTrust::FirstUse, false) => {
                        Self::call_with_ca_roots(
                            &url,
                            &method,
                            token,
                            extra_header,
                            body_bytes.as_deref(),
                            &primary_roots,
                            fallback_roots.as_ref(),
                        )?
                        .map_err(|(ca_err, ca_detail)| {
                            let msg = is_ureq_tls_error(&ca_err).then_some(ca_detail);
                            (ca_err, msg)
                        })
                    }
                    (TlsTrust::FirstUse, true) => {
                        match Self::call_with_ca_roots(
                            &url,
                            &method,
                            token,
                            extra_header,
                            body_bytes.as_deref(),
                            &primary_roots,
                            fallback_roots.as_ref(),
                        )? {
                            Ok(r) => Ok(r),
                            Err((ca_err, _ca_detail)) if is_ureq_cert_error(&ca_err) => {
                                let health_url =
                                    format!("{}/api/health", base.trim_end_matches('/'));
                                let (cfg, seen) = tofu_tls_config();
                                let probe_agent = Self::build_custom_agent(cfg, &health_url)?;
                                match Self::call_once(
                                    &probe_agent,
                                    &health_url,
                                    &Method::GET,
                                    None,
                                    None,
                                    None,
                                ) {
                                    Ok(mut probe_resp) => {
                                        let p_status = probe_resp.status().as_u16();
                                        let p_bytes = probe_resp
                                            .body_mut()
                                            .read_to_vec()
                                            .map_err(|io_e| {
                                                HttpCallError::Other(AccountError::new(
                                                    "network_error",
                                                    io_e.to_string(),
                                                ))
                                            })?;
                                        let p_parsed = if p_status >= 400 {
                                            serde_json::from_slice::<ServerApiErrorBody>(&p_bytes)
                                                .ok()
                                        } else {
                                            None
                                        };
                                        let fp_opt =
                                            *seen.lock().unwrap_or_else(|x| x.into_inner());
                                        let Some(fp) = fp_opt.filter(|_| {
                                            looks_like_api_response(
                                                p_status,
                                                &p_bytes,
                                                p_parsed.as_ref(),
                                            )
                                        }) else {
                                            last_err = Some(AccountError::new(
                                                "tls_error",
                                                "untrusted server failed TOFU API probe",
                                            ));
                                            continue;
                                        };
                                        *learned_fp = Some(fp);
                                        if method == Method::GET
                                            && path == "/api/health"
                                            && token.is_none()
                                            && extra_header.is_none()
                                            && body_bytes.is_none()
                                        {
                                            if p_status >= 400 {
                                                return Err(HttpCallError::Status {
                                                    status: p_status,
                                                    err: error_from_status(
                                                        p_status,
                                                        p_parsed.as_ref(),
                                                    ),
                                                });
                                            }
                                            return Ok((p_status, p_bytes));
                                        }
                                        let pinned =
                                            Self::build_custom_agent(pinned_tls_config(fp), &url)?;
                                        Self::call_once(
                                            &pinned,
                                            &url,
                                            &method,
                                            token,
                                            extra_header,
                                            body_bytes.as_deref(),
                                        )
                                        .map_err(|e| (e, None))
                                    }
                                    Err(pe) => Err((pe, None)),
                                }
                            }
                            Err((ca_err, ca_detail)) => {
                                let msg = is_ureq_tls_error(&ca_err).then_some(ca_detail);
                                Err((ca_err, msg))
                            }
                        }
                    }
                };
            match res {
                Ok(mut resp) => {
                    let status = resp.status().as_u16();
                    let bytes = resp.body_mut().read_to_vec().map_err(|e| {
                        HttpCallError::Other(AccountError::new("network_error", e.to_string()))
                    })?;
                    let parsed = if status >= 400 {
                        serde_json::from_slice::<ServerApiErrorBody>(&bytes).ok()
                    } else {
                        None
                    };
                    if status >= 400 {
                        return Err(HttpCallError::Status {
                            status,
                            err: error_from_status(status, parsed.as_ref()),
                        });
                    }
                    return Ok((status, bytes));
                }
                Err((e, custom_msg)) if is_ureq_tls_error(&e) => {
                    last_err = Some(AccountError::new(
                        "tls_error",
                        custom_msg.unwrap_or_else(|| e.to_string()),
                    ));
                }
                Err((e, _)) => {
                    last_err = Some(AccountError::new("network_error", e.to_string()));
                }
            }
        }
        Err(HttpCallError::Other(last_err.unwrap_or_else(|| {
            AccountError::new("network_error", "request failed")
        })))
    }

    #[allow(clippy::too_many_arguments)]
    fn request_json<R: DeserializeOwned>(
        &self,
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
        let (_status, bytes) = self.request_raw(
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
        serde_json::from_slice(payload).map_err(|e| {
            HttpCallError::Other(AccountError::new(
                "decode_error",
                format!("invalid server JSON: {e}"),
            ))
        })
    }
}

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
    subscription: Option<AccountSubscription>,
    host_bound: Option<BoundAccount>,
    pending_ticket: Option<PendingTicket>,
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
                subscription: None,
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
            subscription: g.subscription.clone(),
        }
    }

    pub fn emit_changed(&self) {
        let state = self.state();
        if let Some(app) = self.app_handle.lock().unwrap().as_ref() {
            emit_ui(app, "account-changed", &state);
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
            g.subscription = None;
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

    fn base_urls_and_trust(&self) -> Result<(String, Vec<String>, TlsTrust), AccountError> {
        let (server, advertised) = {
            let g = self.inner.lock().unwrap();
            (g.server.clone(), g.advertised_api_url.clone())
        };
        let urls = candidate_api_urls(advertised.as_deref(), &server)?;
        let trust = config::current_server_tls_trust(&server);
        Ok((server, urls, trust))
    }

    fn auth_context(&self) -> Result<(String, Vec<String>, TlsTrust, String), AccountError> {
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
        let trust = config::current_server_tls_trust(&server);
        Ok((server, urls, trust, token))
    }

    #[allow(clippy::too_many_arguments)]
    fn call_raw(
        &self,
        server: &str,
        urls: &[String],
        trust: TlsTrust,
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
    ) -> Result<(u16, Vec<u8>), HttpCallError> {
        let mut learned_fp = None;
        let res = self.client.request_raw(
            server,
            urls,
            trust,
            &mut learned_fp,
            method,
            path,
            token,
            extra_header,
            body,
        );
        if let Some(fp) = learned_fp {
            config::remember_server_fingerprint(server, fp);
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    fn call_json<R: DeserializeOwned>(
        &self,
        server: &str,
        urls: &[String],
        trust: TlsTrust,
        method: Method,
        path: &str,
        token: Option<&str>,
        extra_header: Option<(&str, &str)>,
        body: Option<&serde_json::Value>,
    ) -> Result<R, HttpCallError> {
        let mut learned_fp = None;
        let res = self.client.request_json(
            server,
            urls,
            trust,
            &mut learned_fp,
            method,
            path,
            token,
            extra_header,
            body,
        );
        if let Some(fp) = learned_fp {
            config::remember_server_fingerprint(server, fp);
        }
        res
    }

    pub fn prepare_session_update(
        &self,
        server: &str,
        next: Option<&AccountAuth>,
    ) -> Result<Vec<String>, AccountError> {
        config::prepare_account_sessions(server, next)
            .map_err(|e| AccountError::new("config_error", format!("{e:#}")))
    }

    pub fn apply_session(
        &self,
        expected_server: &str,
        next: Option<AccountAuth>,
        subscription: Option<AccountSubscription>,
    ) {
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
            g.subscription = if tok.is_some() { subscription } else { None };
            if tok.is_some() {
                g.pending_ticket = None;
            }
            tok
        };
        let _ = self.auth_tx.send(token);
        self.emit_changed();
    }

    pub fn refresh_profile(&self) -> Result<ProfileRefresh, AccountError> {
        let (server, urls, trust, token) = self.auth_context()?;
        match self.call_json::<MeResponse>(
            &server,
            &urls,
            trust,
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
                self.apply_session(&server, Some(updated.clone()), me.subscription);
                Ok((self.state(), Some((server, Some(updated), entries))))
            }
            Err(HttpCallError::Status {
                status: 401 | 403, ..
            }) => {
                let entries = self.prepare_session_update(&server, None)?;
                self.apply_session(&server, None, None);
                Ok((self.state(), Some((server, None, entries))))
            }
            Err(e) => Err(e.into()),
        }
    }

    pub fn server_info(&self) -> Result<ServerAuthInfo, AccountError> {
        let (server, urls, trust) = self.base_urls_and_trust()?;
        let info: ServerAuthInfo =
            self.call_json(&server, &urls, trust, Method::GET, "/api/health", None, None, None)?;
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
        self.apply_session(&server, Some(auth), resp.subscription);
        Ok((self.state(), server, entries))
    }

    fn post_public<R: DeserializeOwned>(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<(String, R), AccountError> {
        let (server, urls, trust) = self.base_urls_and_trust()?;
        let res = self.call_json(&server, &urls, trust, Method::POST, path, None, None, Some(body))?;
        Ok((server, res))
    }

    fn authed_json<R: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<(String, R), AccountError> {
        let (server, urls, trust, token) = self.auth_context()?;
        let res = self.call_json(
            &server,
            &urls,
            trust,
            method,
            path,
            Some(&token),
            None,
            body,
        )?;
        Ok((server, res))
    }

    fn authed_delete(&self, path: &str) -> Result<String, AccountError> {
        let (server, urls, trust, token) = self.auth_context()?;
        let _ = self.call_raw(
            &server,
            &urls,
            trust,
            Method::DELETE,
            path,
            Some(&token),
            None,
            None,
        )?;
        Ok(server)
    }

    fn to_json<T: Serialize>(value: T) -> Result<serde_json::Value, AccountError> {
        serde_json::to_value(value).map_err(|e| AccountError::new("encode_error", e.to_string()))
    }

    pub fn login_password(
        &self,
        username: String,
        password: String,
        lang: Option<String>,
    ) -> Result<(LoginOutcome, Option<PersistedSessionUpdate>), AccountError> {
        let (host_name, _) = crate::sysinfo::host_identity();
        let mut body = serde_json::json!({
            "username": username.trim(),
            "password": password,
            "clientType": "desktop",
            "clientName": host_name,
        });
        put_nonempty(&mut body, &[("lang", lang.as_deref())]);
        let (server, raw): (String, serde_json::Value) =
            self.post_public("/api/auth/login", &body)?;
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
        let mut body = serde_json::json!({
            "challengeToken": challenge_token.trim(),
            "code": code.trim(),
        });
        put_nonempty(&mut body, &[("email", email.as_deref())]);
        let (server, resp) = self.post_public("/api/auth/login/verify", &body)?;
        self.finish_auth_session(server, resp)
    }

    pub fn send_email_code(
        &self,
        purpose: String,
        email: Option<String>,
        challenge_token: Option<String>,
        lang: Option<String>,
    ) -> Result<SendEmailCodeResult, AccountError> {
        let mut body = serde_json::json!({ "purpose": purpose.trim() });
        put_nonempty(
            &mut body,
            &[
                ("email", email.as_deref()),
                ("challengeToken", challenge_token.as_deref()),
                ("lang", lang.as_deref()),
            ],
        );
        Ok(self.post_public("/api/auth/email/send-code", &body)?.1)
    }

    pub fn confirm_password_reset(
        &self,
        email: String,
        code: String,
        new_password: String,
    ) -> Result<(), AccountError> {
        let body = serde_json::json!({
            "email": email.trim(),
            "code": code.trim(),
            "newPassword": new_password,
        });
        let _: serde_json::Value = self
            .post_public("/api/auth/password-reset/confirm", &body)?
            .1;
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
        let (host_name, _) = crate::sysinfo::host_identity();
        let mut body = serde_json::json!({
            "username": username.trim(),
            "password": password,
            "clientType": "desktop",
            "clientName": host_name,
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
        let (server, resp) = self.post_public("/api/auth/register", &body)?;
        self.finish_auth_session(server, resp)
    }

    pub fn complete_setup(
        &self,
        username: String,
        password: String,
        display_name: Option<String>,
    ) -> Result<(AccountState, String, Vec<String>), AccountError> {
        let mut body = serde_json::json!({
            "username": username.trim(),
            "password": password,
        });
        put_nonempty(&mut body, &[("displayName", display_name.as_deref())]);
        let (server, resp) = self.post_public("/api/setup", &body)?;
        self.finish_auth_session(server, resp)
    }

    pub fn start_browser_login(&self) -> Result<BrowserLoginStart, AccountError> {
        let (host_name, _) = crate::sysinfo::host_identity();
        let body = serde_json::json!({ "clientName": host_name });
        let (server, ticket): (String, TicketResponse) =
            self.post_public("/api/auth/ticket", &body)?;
        let ticket_id = validate_path_segment(&ticket.ticket_id)?.to_string();
        let base = resolve_api_url(
            self.inner.lock().unwrap().advertised_api_url.as_deref(),
            &server,
        )?;
        let login_url = format!("{base}/manage/login?ticketId={ticket_id}");
        update::open_external_url(&login_url)
            .map_err(|e| AccountError::new("open_browser_failed", format!("{e:#}")))?;
        {
            let mut g = self.inner.lock().unwrap();
            if g.server == server {
                g.pending_ticket = Some(PendingTicket {
                    server,
                    ticket_id: ticket_id.clone(),
                    poll_secret: ticket.poll_secret,
                });
            }
        }
        self.emit_changed();
        Ok(BrowserLoginStart {
            ticket_id,
            expires_in_secs: ticket.expires_in_secs,
        })
    }

    pub fn poll_browser_login(
        &self,
    ) -> Result<(BrowserLoginPoll, Option<PersistedSessionUpdate>), AccountError> {
        let ticket = self
            .inner
            .lock()
            .unwrap()
            .pending_ticket
            .clone()
            .ok_or_else(|| AccountError::new("no_pending_ticket", "no pending browser login"))?;
        let ticket_id = validate_path_segment(&ticket.ticket_id)?.to_string();
        let (server, urls, trust) = self.base_urls_and_trust()?;
        if ticket.server != server {
            self.cancel_browser_login();
            return Err(AccountError::new(
                "ticket_expired",
                "server changed during browser login",
            ));
        }
        let path = format!("/api/auth/ticket/{ticket_id}");
        match self.call_json::<PollTicketResponse>(
            &server,
            &urls,
            trust,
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
                    self.apply_session(&server, Some(auth), resp.subscription);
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
        if let (Ok(urls), Some(tok)) = (candidate_api_urls(advertised.as_deref(), &server), token) {
            let trust = config::current_server_tls_trust(&server);
            let _ = self.call_raw(
                &server,
                &urls,
                trust,
                Method::POST,
                "/api/auth/logout",
                Some(&tok),
                None,
                None,
            );
        }
        let entries = self.prepare_session_update(&server, None)?;
        self.apply_session(&server, None, None);
        Ok((self.state(), server, entries))
    }

    pub fn open_portal(&self) -> Result<(), AccountError> {
        let g = self.inner.lock().unwrap();
        let url = resolve_api_url(g.advertised_api_url.as_deref(), &g.server)?;
        drop(g);
        update::open_external_url(&format!("{}/manage", url.trim_end_matches('/')))
            .map_err(|e| AccountError::new("open_browser_failed", format!("{e:#}")))
    }

    pub fn bind_host(
        &self,
        alias: Option<String>,
        code: Option<u32>,
        host_key: Option<String>,
    ) -> Result<(OwnedDevice, config::HostBinding), AccountError> {
        let (hostname, os) = crate::sysinfo::host_identity();
        let body = serde_json::json!({
            "hostname": hostname,
            "os": os,
            "alias": alias,
            "hostKey": host_key,
            "machineId": crate::sysinfo::machine_id(),
            "code": code,
        });
        let (server, resp): (String, BindDeviceResponse) =
            self.authed_json(Method::POST, "/api/devices/bind", Some(&body))?;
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
        Ok(self.authed_json(Method::GET, "/api/devices", None)?.1)
    }

    pub fn update_owned(
        &self,
        id: &str,
        patch: UpdateDevicePatch,
    ) -> Result<OwnedDevice, AccountError> {
        let id = validate_path_segment(id)?;
        let body = Self::to_json(patch)?;
        let res: DeviceWrapper =
            self.authed_json(Method::PATCH, &format!("/api/devices/owned/{id}"), Some(&body))?.1;
        Ok(res.device)
    }

    pub fn unbind_owned(&self, id: &str) -> Result<String, AccountError> {
        let id = validate_path_segment(id)?;
        self.authed_delete(&format!("/api/devices/owned/{id}"))
    }

    pub fn upsert_saved(&self, input: UpsertSavedDeviceInput) -> Result<SavedDevice, AccountError> {
        let body = Self::to_json(input)?;
        let res: SavedWrapper =
            self.authed_json(Method::POST, "/api/devices/saved", Some(&body))?.1;
        Ok(res.device)
    }

    pub fn update_saved(
        &self,
        id: &str,
        patch: UpdateDevicePatch,
    ) -> Result<SavedDevice, AccountError> {
        let id = validate_path_segment(id)?;
        let body = Self::to_json(patch)?;
        let res: SavedWrapper =
            self.authed_json(Method::PATCH, &format!("/api/devices/saved/{id}"), Some(&body))?.1;
        Ok(res.device)
    }

    pub fn delete_saved(&self, id: &str) -> Result<(), AccountError> {
        let id = validate_path_segment(id)?;
        self.authed_delete(&format!("/api/devices/saved/{id}"))?;
        Ok(())
    }

    pub fn create_group(
        &self,
        name: String,
        sort_order: Option<i64>,
    ) -> Result<DeviceGroup, AccountError> {
        let body = serde_json::json!({ "name": name, "sortOrder": sort_order });
        let res: GroupWrapper =
            self.authed_json(Method::POST, "/api/devices/groups", Some(&body))?.1;
        Ok(res.group)
    }

    pub fn update_group(
        &self,
        id: &str,
        name: Option<String>,
        sort_order: Option<i64>,
    ) -> Result<DeviceGroup, AccountError> {
        let id = validate_path_segment(id)?;
        let body = serde_json::json!({ "name": name, "sortOrder": sort_order });
        let res: GroupWrapper =
            self.authed_json(Method::PATCH, &format!("/api/devices/groups/{id}"), Some(&body))?.1;
        Ok(res.group)
    }

    pub fn delete_group(&self, id: &str) -> Result<(), AccountError> {
        let id = validate_path_segment(id)?;
        self.authed_delete(&format!("/api/devices/groups/{id}"))?;
        Ok(())
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_link::account::PinnedVerifier;
    use rustls::client::danger::ServerCertVerifier;
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use sha2::{Digest, Sha256};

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

    #[test]
    fn self_signed_https_pinned_mismatch_and_tofu_flows() {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};

        let _ = rustls::crypto::ring::default_provider().install_default();
        let ck = rcgen::generate_simple_self_signed(vec!["airhand".into(), "localhost".into()])
            .unwrap();
        let der = CertificateDer::from(ck.cert.der().to_vec());
        let fp: [u8; 32] = Sha256::digest(der.as_ref()).into();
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

        let client = ApiClient::new();
        let urls = vec![format!("https://{addr}")];

        // 1. Pinned fingerprint matches -> Ok and no learned_fp
        let mut learned = None;
        let ok = client.request_raw(
            "127.0.0.1:4433",
            &urls,
            TlsTrust::Pinned(fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
        );
        assert!(ok.is_ok(), "expected pinned request to succeed");
        assert_eq!(learned, None);

        // 2. Pinned fingerprint mismatches -> tls_error
        let mut learned = None;
        let bad = client.request_raw(
            "127.0.0.1:4433",
            &urls,
            TlsTrust::Pinned([0u8; 32]),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
        );
        match bad {
            Err(HttpCallError::Other(err)) => assert_eq!(err.code, "tls_error"),
            other => panic!("expected tls_error, got {:?}", other.map(|(s, _)| s)),
        }

        // 3. FirstUse on same host -> Ok and captures learned_fp
        let mut learned = None;
        let tofu = client.request_raw(
            "127.0.0.1:4433",
            &urls,
            TlsTrust::FirstUse,
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
        );
        assert!(tofu.is_ok(), "expected same-host TOFU to succeed");
        assert_eq!(learned, Some(fp));

        // 4. FirstUse on different host -> tls_error and no learned_fp
        let mut learned = None;
        let cross = client.request_raw(
            "other.example.com:4433",
            &urls,
            TlsTrust::FirstUse,
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
        );
        match cross {
            Err(HttpCallError::Other(err)) => assert_eq!(err.code, "tls_error"),
            other => panic!("expected tls_error, got {:?}", other.map(|(s, _)| s)),
        }
        assert_eq!(learned, None);
    }

    #[test]
    fn path_segment_rejects_traversal_and_delimiters() {
        for bad in ["", ".", "..", "../admin", "a/b", "a\\b", "x?y=1", "x#frag", "a b"] {
            assert!(
                validate_path_segment(bad).is_err(),
                "expected invalid path segment {bad:?} to be rejected"
            );
        }
        assert_eq!(validate_path_segment("dev_123-abc.ok").unwrap(), "dev_123-abc.ok");
    }

    #[test]
    fn first_use_probes_health_unauthenticated_before_sending_bearer_token() {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};

        let _ = rustls::crypto::ring::default_provider().install_default();
        let ck = rcgen::generate_simple_self_signed(vec!["airhand".into(), "localhost".into()])
            .unwrap();
        let der = CertificateDer::from(ck.cert.der().to_vec());
        let fp: [u8; 32] = Sha256::digest(der.as_ref()).into();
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
        let seen_reqs = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_srv = Arc::clone(&seen_reqs);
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
                let mut buf = [0u8; 4096];
                let Ok(n) = stream.read(&mut buf) else {
                    continue;
                };
                if n == 0 {
                    continue;
                }
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let is_health = raw.starts_with("GET /api/health ");
                seen_srv.lock().unwrap().push(raw);
                let payload = if is_health {
                    serde_json::json!({
                        "needsSetup": false,
                        "registrationMode": "admin_only",
                        "guestRelayKbps": 1000,
                        "publicApiUrl": null,
                        "oauth": { "google": false, "github": false, "wechat": false }
                    })
                } else {
                    serde_json::json!({
                        "user": {
                            "id": "u1",
                            "username": "alice",
                            "displayName": "Alice",
                            "email": "a@example.com",
                            "emailVerified": true,
                            "role": "user"
                        }
                    })
                }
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

        let client = ApiClient::new();
        let urls = vec![format!("https://{addr}")];
        let mut learned = None;
        let res = client.request_raw(
            "127.0.0.1:4433",
            &urls,
            TlsTrust::FirstUse,
            &mut learned,
            Method::GET,
            "/api/auth/me",
            Some("super-secret-bearer-token"),
            None,
            None,
        );
        assert!(res.is_ok(), "authenticated FirstUse flow failed: {res:?}");
        assert_eq!(learned, Some(fp));

        let reqs = seen_reqs.lock().unwrap();
        assert_eq!(reqs.len(), 2, "expected unauthenticated /api/health probe then /api/auth/me");
        assert!(reqs[0].starts_with("GET /api/health "));
        assert!(!reqs[0].contains("super-secret-bearer-token"));
        assert!(!reqs[0].to_ascii_lowercase().contains("authorization:"));
        assert!(reqs[1].starts_with("GET /api/auth/me "));
        assert!(reqs[1].contains("super-secret-bearer-token"));
    }

    #[test]
    fn pinned_relay_accepts_ca_signed_https_and_rejects_untrusted_self_signed() {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use std::net::TcpListener;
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
        let test_roots = RootCerts::new_with_certs(&[ca_cert]);
        let unrelated_fp = [0x42u8; 32];
        let client = ApiClient::new();

        // 1. CA-signed HTTPS server on same host as pinned relay -> succeeds with CA verifier
        let (ca_addr, _ca_guard) = spawn_https_server(
            leaf.der().clone(),
            PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
        );
        let ca_urls = vec![format!("https://{ca_addr}")];
        let mut learned = None;
        let ca_res = client.request_raw_with_default_roots(
            "127.0.0.1:4433",
            &ca_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            test_roots.clone(),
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
        let self_ok = client.request_raw_with_default_roots(
            "127.0.0.1:4433",
            &self_urls,
            TlsTrust::Pinned(self_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            test_roots.clone(),
        );
        assert!(
            matches!(self_ok, Ok((200, _))),
            "expected matching self-signed HTTPS request to succeed via pin fallback, got {self_ok:?}"
        );
        assert_eq!(learned, None);

        let mut learned = None;
        let self_bad = client.request_raw_with_default_roots(
            "127.0.0.1:4433",
            &self_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            test_roots,
        );
        match self_bad {
            Err(HttpCallError::Other(err)) => assert_eq!(err.code, "tls_error"),
            other => panic!("expected tls_error, got {other:?}"),
        }
        assert_eq!(learned, None);
    }

    #[test]
    fn platform_ca_failure_falls_back_to_webpki_and_preserves_ca_error_on_pin_mismatch() {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};

        let _ = rustls::crypto::ring::default_provider().install_default();

        fn build_test_ca() -> rcgen::CertifiedIssuer<'static, rcgen::KeyPair> {
            let mut ca_params = rcgen::CertificateParams::default();
            ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
            ca_params.key_usages = vec![
                rcgen::KeyUsagePurpose::KeyCertSign,
                rcgen::KeyUsagePurpose::CrlSign,
            ];
            let ca_key = rcgen::KeyPair::generate().unwrap();
            rcgen::CertifiedIssuer::self_signed(ca_params, ca_key).unwrap()
        }

        let ca_platform = build_test_ca();
        let ca_webpki = build_test_ca();

        let mut leaf_params =
            rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap();
        leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = leaf_params.signed_by(&leaf_key, &ca_webpki).unwrap();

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

        let platform_cert = ureq::tls::Certificate::from_der(ca_platform.der().as_ref()).to_owned();
        let webpki_cert = ureq::tls::Certificate::from_der(ca_webpki.der().as_ref()).to_owned();
        let primary_roots = RootCerts::new_with_certs(&[platform_cert]);
        let fallback_roots = RootCerts::new_with_certs(&[webpki_cert]);
        let unrelated_fp = [0x42u8; 32];
        let client = ApiClient::new();

        let (ca_addr, _ca_guard) = spawn_https_server(
            leaf.der().clone(),
            PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
        );
        let ca_urls = vec![format!("https://{ca_addr}")];

        // 1. Pinned relay, same host, primary CA rejects while fallback CA validates -> succeeds
        let mut learned = None;
        let pinned_res = client.request_raw_with_roots(
            "127.0.0.1:4433",
            &ca_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            primary_roots.clone(),
            Some(fallback_roots.clone()),
        );
        assert!(
            matches!(pinned_res, Ok((200, _))),
            "expected fallback CA roots to succeed for Pinned trust, got {pinned_res:?}"
        );
        assert_eq!(learned, None);

        // 2. FirstUse, same host, primary CA rejects while fallback CA validates -> succeeds without TOFU
        let mut learned = None;
        let first_use_res = client.request_raw_with_roots(
            "127.0.0.1:4433",
            &ca_urls,
            TlsTrust::FirstUse,
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            primary_roots.clone(),
            Some(fallback_roots.clone()),
        );
        assert!(
            matches!(first_use_res, Ok((200, _))),
            "expected fallback CA roots to succeed for FirstUse without TOFU, got {first_use_res:?}"
        );
        assert_eq!(learned, None);

        // 3. Pinned relay, cross host -> fallback CA validates
        let mut learned = None;
        let cross_host_res = client.request_raw_with_roots(
            "other.example.com:4433",
            &ca_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            primary_roots.clone(),
            Some(fallback_roots.clone()),
        );
        assert!(
            matches!(cross_host_res, Ok((200, _))),
            "expected fallback CA roots to succeed for cross-host API, got {cross_host_res:?}"
        );
        assert_eq!(learned, None);

        let (self_addr, _self_guard) = spawn_https_server(
            self_der,
            PrivatePkcs8KeyDer::from(self_signed.signing_key.serialize_der()),
        );
        let self_urls = vec![format!("https://{self_addr}")];

        // 4. Untrusted self-signed cert with mismatched pin -> fails with tls_error preserving CA detail
        let mut learned = None;
        let self_bad = client.request_raw_with_roots(
            "127.0.0.1:4433",
            &self_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            primary_roots.clone(),
            Some(fallback_roots.clone()),
        );
        match self_bad {
            Err(HttpCallError::Other(err)) => {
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
            other => panic!("expected tls_error, got {other:?}"),
        }
        assert_eq!(learned, None);

        // 5. Matching self-signed cert with pinned fp -> succeeds via pin fallback
        let mut learned = None;
        let self_ok = client.request_raw_with_roots(
            "127.0.0.1:4433",
            &self_urls,
            TlsTrust::Pinned(self_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            primary_roots,
            Some(fallback_roots),
        );
        assert!(
            matches!(self_ok, Ok((200, _))),
            "expected matching self-signed HTTPS request to succeed via pin fallback, got {self_ok:?}"
        );
        assert_eq!(learned, None);
    }
}
