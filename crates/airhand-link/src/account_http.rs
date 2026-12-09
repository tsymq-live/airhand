use std::fmt;
use std::io::{Read, Write};
use std::sync::Arc;

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use serde::de::DeserializeOwned;
use tracing::warn;
pub use ureq::http::Method;
pub use ureq::tls::{Certificate as TlsCertificate, RootCerts, TlsConfig};
use ureq::unversioned::resolver::DefaultResolver;
#[cfg(feature = "account-http-socks")]
use ureq::unversioned::transport::SocksConnector;
use ureq::unversioned::transport::{
    Buffers, ConnectProxyConnector, ConnectionDetails, Connector, Either, LazyBuffers,
    NextTimeout, TcpConnector, Transport, TransportAdapter,
};
use ureq::{Agent, Error as UreqError};

use crate::account::{
    AccountError, HTTP_TIMEOUT, ServerApiErrorBody, TlsTrust, error_from_status, is_valid_http_base,
    looks_like_api_response, pinned_tls_config, tofu_tls_config, url_matches_relay_host,
};

const MAX_HTTP_BODY: u64 = 4 * 1024 * 1024;

pub type ProxyResolver<'a> = &'a dyn Fn(&str) -> Result<Option<ureq::Proxy>, AccountError>;

#[derive(Debug)]
pub enum HttpCallError {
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

fn rustls_error_of(err: &UreqError) -> Option<&rustls::Error> {
    match err {
        UreqError::Rustls(e) => Some(e),
        UreqError::Io(e) => e
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<rustls::Error>()),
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

fn base_config_with_roots(
    target_url: &str,
    roots: Option<RootCerts>,
    proxy_for_url: Option<ProxyResolver<'_>>,
) -> Result<ureq::config::Config, HttpCallError> {
    let proxy = match proxy_for_url {
        Some(resolver) => resolver(target_url).map_err(HttpCallError::Other)?,
        None => None,
    };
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

fn build_default_agent_with_roots(
    target_url: &str,
    roots: RootCerts,
    proxy_for_url: Option<ProxyResolver<'_>>,
) -> Result<Agent, HttpCallError> {
    Ok(Agent::new_with_config(base_config_with_roots(
        target_url,
        Some(roots),
        proxy_for_url,
    )?))
}

fn build_custom_agent(
    tls_config: Arc<ClientConfig>,
    target_url: &str,
    proxy_for_url: Option<ProxyResolver<'_>>,
) -> Result<Agent, HttpCallError> {
    let uri: ureq::http::Uri = target_url.parse().map_err(|e| {
        HttpCallError::Other(AccountError::new("invalid_url", format!("{e}")))
    })?;
    if !uri
        .scheme_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("https"))
    {
        return Err(HttpCallError::Other(AccountError::new(
            "invalid_url",
            "pinned TLS requires https URL",
        )));
    }
    let authority = uri.authority().ok_or_else(|| {
        HttpCallError::Other(AccountError::new("invalid_url", "missing URI authority"))
    })?;
    let target_host = authority
        .host()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let target_port = authority.port_u16().unwrap_or(443);
    let pinned = PinnedRustlsConnector::new(tls_config, target_host, target_port);
    #[cfg(feature = "account-http-socks")]
    let connector = ()
        .chain(SocksConnector::default())
        .chain(ConnectProxyConnector::default())
        .chain(TcpConnector::default())
        .chain(pinned);
    #[cfg(not(feature = "account-http-socks"))]
    let connector = ()
        .chain(ConnectProxyConnector::default())
        .chain(TcpConnector::default())
        .chain(pinned);
    Ok(Agent::with_parts(
        base_config_with_roots(target_url, None, proxy_for_url)?,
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
    proxy_for_url: Option<ProxyResolver<'_>>,
) -> Result<Result<ureq::http::Response<ureq::Body>, (UreqError, String)>, HttpCallError> {
    let primary_agent =
        build_default_agent_with_roots(url, primary_roots.clone(), proxy_for_url)?;
    match call_once(&primary_agent, url, method, token, extra_header, body) {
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
                let fb_agent =
                    build_default_agent_with_roots(url, fb_roots.clone(), proxy_for_url)?;
                match call_once(&fb_agent, url, method, token, extra_header, body) {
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

fn read_checked_response(
    mut resp: ureq::http::Response<ureq::Body>,
) -> Result<(u16, Vec<u8>, Option<ServerApiErrorBody>), HttpCallError> {
    let status = resp.status().as_u16();
    if (300..400).contains(&status) {
        return Err(HttpCallError::Other(AccountError::new(
            "redirect_blocked",
            format!("unexpected HTTP redirect {status}"),
        )));
    }
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(MAX_HTTP_BODY)
        .read_to_vec()
        .map_err(|e| HttpCallError::Other(AccountError::new("network_error", e.to_string())))?;
    let parsed = if status >= 400 {
        serde_json::from_slice::<ServerApiErrorBody>(&bytes).ok()
    } else {
        None
    };
    Ok((status, bytes, parsed))
}

#[allow(clippy::too_many_arguments)]
pub fn request_raw_with_roots(
    relay_server: &str,
    base_urls: &[String],
    trust: TlsTrust,
    learned_fp: &mut Option<[u8; 32]>,
    method: Method,
    path: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<&serde_json::Value>,
    primary_roots: &RootCerts,
    fallback_roots: Option<&RootCerts>,
    proxy_for_url: Option<ProxyResolver<'_>>,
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
        if !is_valid_http_base(base) {
            last_err = Some(AccountError::new("invalid_url", "invalid API base URL"));
            continue;
        }
        let base_trimmed = base.trim().trim_end_matches('/');
        let url = format!("{base_trimmed}{path}");
        let is_https = url
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"));
        let matches_relay = is_https && url_matches_relay_host(&url, relay_server);

        let res: Result<ureq::http::Response<ureq::Body>, (UreqError, Option<String>)> =
            match (trust, matches_relay) {
                (TlsTrust::Pinned(fp), true) => {
                    match call_with_ca_roots(
                        &url,
                        &method,
                        token,
                        extra_header,
                        body_bytes.as_deref(),
                        primary_roots,
                        fallback_roots,
                        proxy_for_url,
                    )? {
                        Ok(r) => Ok(r),
                        Err((ca_err, ca_detail)) if is_ureq_cert_error(&ca_err) => {
                            let custom =
                                build_custom_agent(pinned_tls_config(fp), &url, proxy_for_url)?;
                            match call_once(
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
                    call_with_ca_roots(
                        &url,
                        &method,
                        token,
                        extra_header,
                        body_bytes.as_deref(),
                        primary_roots,
                        fallback_roots,
                        proxy_for_url,
                    )?
                    .map_err(|(ca_err, ca_detail)| {
                        let msg = is_ureq_tls_error(&ca_err).then_some(ca_detail);
                        (ca_err, msg)
                    })
                }
                (TlsTrust::FirstUse, true) => {
                    match call_with_ca_roots(
                        &url,
                        &method,
                        token,
                        extra_header,
                        body_bytes.as_deref(),
                        primary_roots,
                        fallback_roots,
                        proxy_for_url,
                    )? {
                        Ok(r) => Ok(r),
                        Err((ca_err, _ca_detail)) if is_ureq_cert_error(&ca_err) => {
                            let health_url = format!("{base_trimmed}/api/health");
                            let (cfg, seen) = tofu_tls_config();
                            let probe_agent =
                                build_custom_agent(cfg, &health_url, proxy_for_url)?;
                            match call_once(
                                &probe_agent,
                                &health_url,
                                &Method::GET,
                                None,
                                None,
                                None,
                            ) {
                                Ok(probe_resp) => {
                                    let (p_status, p_bytes, p_parsed) =
                                        read_checked_response(probe_resp)?;
                                    let fp_opt =
                                        *seen.lock().unwrap_or_else(|err| err.into_inner());
                                    let Some(fp) = fp_opt.filter(|_| {
                                        looks_like_api_response(
                                            p_status,
                                            &p_bytes,
                                            p_parsed.as_ref(),
                                        )
                                    }) else {
                                        last_err = Some(AccountError::new(
                                            "tls_error",
                                            "untrusted server did not return a valid API response",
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
                                    let pinned = build_custom_agent(
                                        pinned_tls_config(fp),
                                        &url,
                                        proxy_for_url,
                                    )?;
                                    call_once(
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
            Ok(resp) => {
                let (status, bytes, parsed) = read_checked_response(resp)?;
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
pub fn request_raw(
    relay_server: &str,
    base_urls: &[String],
    trust: TlsTrust,
    learned_fp: &mut Option<[u8; 32]>,
    method: Method,
    path: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<&serde_json::Value>,
    proxy_for_url: Option<ProxyResolver<'_>>,
) -> Result<(u16, Vec<u8>), HttpCallError> {
    request_raw_with_roots(
        relay_server,
        base_urls,
        trust,
        learned_fp,
        method,
        path,
        token,
        extra_header,
        body,
        &RootCerts::WebPki,
        None,
        proxy_for_url,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn request_json_with_roots<R: DeserializeOwned>(
    relay_server: &str,
    base_urls: &[String],
    trust: TlsTrust,
    learned_fp: &mut Option<[u8; 32]>,
    method: Method,
    path: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<&serde_json::Value>,
    primary_roots: &RootCerts,
    fallback_roots: Option<&RootCerts>,
    proxy_for_url: Option<ProxyResolver<'_>>,
) -> Result<R, HttpCallError> {
    let (_status, bytes) = request_raw_with_roots(
        relay_server,
        base_urls,
        trust,
        learned_fp,
        method,
        path,
        token,
        extra_header,
        body,
        primary_roots,
        fallback_roots,
        proxy_for_url,
    )?;
    decode_json(&bytes).map_err(HttpCallError::Other)
}

#[allow(clippy::too_many_arguments)]
pub fn request_json<R: DeserializeOwned>(
    relay_server: &str,
    base_urls: &[String],
    trust: TlsTrust,
    learned_fp: &mut Option<[u8; 32]>,
    method: Method,
    path: &str,
    token: Option<&str>,
    extra_header: Option<(&str, &str)>,
    body: Option<&serde_json::Value>,
    proxy_for_url: Option<ProxyResolver<'_>>,
) -> Result<R, HttpCallError> {
    request_json_with_roots(
        relay_server,
        base_urls,
        trust,
        learned_fp,
        method,
        path,
        token,
        extra_header,
        body,
        &RootCerts::WebPki,
        None,
        proxy_for_url,
    )
}

fn decode_json<R: DeserializeOwned>(bytes: &[u8]) -> Result<R, AccountError> {
    let payload = if bytes.is_empty() {
        b"{}".as_slice()
    } else {
        bytes
    };
    serde_json::from_slice(payload)
        .map_err(|e| AccountError::new("decode_error", format!("invalid server JSON: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
    use sha2::{Digest, Sha256};
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};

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

    #[test]
    fn redirects_are_blocked() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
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
        let mut learned = None;
        let urls = vec![format!("http://{addr}")];
        let res = request_raw(
            "127.0.0.1:4433",
            &urls,
            TlsTrust::FirstUse,
            &mut learned,
            Method::GET,
            "/api/server/info",
            None,
            None,
            None,
            None,
        );
        srv.join().unwrap();
        match res {
            Err(HttpCallError::Other(err)) => assert_eq!(err.code, "redirect_blocked"),
            other => panic!("expected redirect_blocked, got {other:?}"),
        }
    }

    #[test]
    fn non_loopback_plaintext_http_base_is_rejected() {
        let mut learned = None;
        let urls = vec!["http://example.com".to_string()];
        let res = request_raw(
            "example.com:4433",
            &urls,
            TlsTrust::FirstUse,
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            None,
        );
        match res {
            Err(HttpCallError::Other(err)) => assert_eq!(err.code, "invalid_url"),
            other => panic!("expected invalid_url, got {other:?}"),
        }
    }

    #[test]
    fn tofu_probes_health_before_sending_credentials() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let ck = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let der = CertificateDer::from(ck.cert.der().to_vec());
        let expected_fp: [u8; 32] = Sha256::digest(der.as_ref()).into();
        let key = PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der()).into();
        let srv_cfg = Arc::new(
            rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![der], key)
                .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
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
                let mut reader = BufReader::new(&mut stream);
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
                seen_reqs_srv
                    .lock()
                    .unwrap()
                    .push(format!("{head}{}", String::from_utf8_lossy(&body)));
                let payload = if req_line.starts_with("GET /api/health ") {
                    serde_json::json!({ "ok": true }).to_string()
                } else {
                    serde_json::json!({ "sessionToken": "tok_tofu_login" }).to_string()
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
        let _guard = StopGuard(stop, addr, Some(srv));

        let mut learned = None;
        let urls = vec![format!("https://{addr}")];
        let body = serde_json::json!({ "username": "alice", "password": "secret-password-value" });
        let (st, raw) = request_raw(
            "127.0.0.1:4433",
            &urls,
            TlsTrust::FirstUse,
            &mut learned,
            Method::POST,
            "/api/auth/login",
            None,
            None,
            Some(&body),
            None,
        )
        .unwrap();
        assert_eq!(st, 200);
        let v: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(v["sessionToken"], "tok_tofu_login");
        assert_eq!(learned, Some(expected_fp));

        let log = seen_reqs.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert!(log[0].starts_with("GET /api/health "));
        assert!(!log[0].contains("secret-password-value"));
        assert!(log[1].starts_with("POST /api/auth/login "));
        assert!(log[1].contains("secret-password-value"));
    }

    #[test]
    fn ca_fallback_and_pinned_fallback_preserve_ca_error_detail() {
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

        let platform_cert = ureq::tls::Certificate::from_der(ca_platform.der().as_ref()).to_owned();
        let webpki_cert = ureq::tls::Certificate::from_der(ca_webpki.der().as_ref()).to_owned();
        let primary_roots = RootCerts::new_with_certs(&[platform_cert]);
        let fallback_roots = RootCerts::new_with_certs(&[webpki_cert]);
        let unrelated_fp = [0x42u8; 32];

        let (ca_addr, _ca_guard) = spawn_https_server(
            leaf.der().clone(),
            PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
        );
        let ca_urls = vec![format!("https://{ca_addr}")];

        // 1. Pinned relay, primary CA rejects while fallback CA validates -> succeeds
        let mut learned = None;
        let pinned_res = request_raw_with_roots(
            "127.0.0.1:4433",
            &ca_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            &primary_roots,
            Some(&fallback_roots),
            None,
        );
        assert!(matches!(pinned_res, Ok((200, _))));
        assert_eq!(learned, None);

        // 2. FirstUse, primary CA rejects while fallback CA validates -> succeeds without TOFU
        let mut learned = None;
        let first_use_res = request_raw_with_roots(
            "127.0.0.1:4433",
            &ca_urls,
            TlsTrust::FirstUse,
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            &primary_roots,
            Some(&fallback_roots),
            None,
        );
        assert!(matches!(first_use_res, Ok((200, _))));
        assert_eq!(learned, None);

        // 3. Cross-host -> fallback CA validates without pin/TOFU
        let mut learned = None;
        let cross_host_res = request_raw_with_roots(
            "other.example.com:4433",
            &ca_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            &primary_roots,
            Some(&fallback_roots),
            None,
        );
        assert!(matches!(cross_host_res, Ok((200, _))));
        assert_eq!(learned, None);

        // 4 & 5. Self-signed cert -> mismatched pin fails with (CA: ...), matching pin succeeds
        let (self_addr, _self_guard) = spawn_https_server(
            self_der,
            PrivatePkcs8KeyDer::from(self_signed.signing_key.serialize_der()),
        );
        let self_urls = vec![format!("https://{self_addr}")];

        let mut learned = None;
        let self_bad = request_raw_with_roots(
            "127.0.0.1:4433",
            &self_urls,
            TlsTrust::Pinned(unrelated_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            &primary_roots,
            Some(&fallback_roots),
            None,
        );
        match self_bad {
            Err(HttpCallError::Other(err)) => {
                assert_eq!(err.code, "tls_error");
                assert!(err.message.contains("server certificate fingerprint mismatch"));
                assert!(err.message.contains("(CA:"));
            }
            other => panic!("expected tls_error, got {other:?}"),
        }

        let mut learned = None;
        let self_ok = request_raw_with_roots(
            "127.0.0.1:4433",
            &self_urls,
            TlsTrust::Pinned(self_fp),
            &mut learned,
            Method::GET,
            "/api/health",
            None,
            None,
            None,
            &primary_roots,
            Some(&fallback_roots),
            None,
        );
        assert!(matches!(self_ok, Ok((200, _))));
    }
}
