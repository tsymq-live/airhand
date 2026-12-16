use std::collections::HashMap;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airhand_link::LinkConfig;
use axum::Router;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY,
    STRICT_TRANSPORT_SECURITY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::get;
use hyper::body::Incoming;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt;
use tower_http::services::ServeDir;
use tracing::{debug, warn};

use crate::account;
use crate::auth::{self, Auth};
use crate::console;

pub struct App {
    pub link: Arc<LinkConfig>,
    pub auth: Option<Auth>,
    pub identity: airhand_link::secure::Identity,
    pub account: Arc<account::AccountHub>,
    pub trust_proxy: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Conn {
    pub tls: bool,
}

const CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; worker-src 'self' blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_CONNS: usize = 1024;
const MAX_CONNS_PER_IP: usize = 64;
const MAX_HTTP_HEADER_BUF: usize = 64 * 1024;
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) fn is_trusted_proxy_ip(ip: IpAddr) -> bool {
    let canonical = ip.to_canonical();
    canonical.is_loopback()
        || match canonical {
            IpAddr::V4(v4) => v4.is_private(),
            IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) == 0xfc00,
        }
}

pub(crate) fn is_trusted_proxy_peer(peer: SocketAddr) -> bool {
    is_trusted_proxy_ip(peer.ip())
}

pub(crate) fn is_https_request(
    headers: &HeaderMap,
    conn: Option<&Conn>,
    peer: Option<SocketAddr>,
    trust_proxy: bool,
) -> bool {
    if conn.is_some_and(|c| c.tls) {
        return true;
    }
    if trust_proxy
        && peer.is_some_and(is_trusted_proxy_peer)
        && let Some(proto) = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
    {
        return proto.trim().eq_ignore_ascii_case("https");
    }
    false
}

pub(crate) fn client_ip(headers: &HeaderMap, peer: Option<SocketAddr>, trust_proxy: bool) -> IpAddr {
    let peer_ip = peer
        .map(|p| p.ip().to_canonical())
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    if trust_proxy
        && peer.is_some_and(is_trusted_proxy_peer)
        && let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
    {
        let parsed: Vec<IpAddr> = xff
            .split(',')
            .filter_map(|part| part.trim().parse::<IpAddr>().ok().map(|ip| ip.to_canonical()))
            .collect();
        if let Some(ip) = parsed
            .iter()
            .rev()
            .copied()
            .find(|ip| !is_trusted_proxy_ip(*ip))
        {
            return ip;
        }
        if let Some(ip) = parsed.last().copied() {
            return ip;
        }
    }
    peer_ip
}

pub fn router(app: Arc<App>, root: &Path) -> Router {
    let base = Router::new()
        .route("/ws", get(console::upgrade))
        .fallback_service(ServeDir::new(root))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES));
    base.nest("/api/account", account::routes())
        .layer(middleware::from_fn_with_state(
            app.clone(),
            account::session_cookie,
        ))
        .layer(middleware::from_fn_with_state(app.clone(), auth::check))
        .layer(middleware::from_fn_with_state(app.clone(), headers))
        .with_state(app)
}

async fn headers(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let is_asset_path = path.starts_with("/assets/");
    let is_api = path.starts_with("/api/");
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0);
    let conn = req.extensions().get::<Conn>().copied();
    let is_https = is_https_request(req.headers(), conn.as_ref(), peer, app.trust_proxy);
    let mut res = next.run(req).await;
    if res.status() == StatusCode::SWITCHING_PROTOCOLS {
        return res;
    }
    let is_html = res
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/html"));
    let cache = if is_api || !res.status().is_success() {
        "no-store"
    } else if is_asset_path && !is_html {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let h = res.headers_mut();
    h.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static(cache));
    if is_https {
        h.insert(
            STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000; includeSubDomains"),
        );
    }
    res
}

struct IpConnGuard {
    ip: IpAddr,
    counts: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

impl Drop for IpConnGuard {
    fn drop(&mut self) {
        let mut map = self.counts.lock().unwrap();
        if let Some(n) = map.get_mut(&self.ip) {
            if *n <= 1 {
                map.remove(&self.ip);
            } else {
                *n -= 1;
            }
        }
    }
}

fn try_enter_ip(
    counts: &Arc<Mutex<HashMap<IpAddr, usize>>>,
    ip: IpAddr,
) -> Option<IpConnGuard> {
    let mut map = counts.lock().unwrap();
    let count = map.get(&ip).copied().unwrap_or(0);
    if count >= MAX_CONNS_PER_IP {
        return None;
    }
    map.insert(ip, count + 1);
    Some(IpConnGuard {
        ip,
        counts: counts.clone(),
    })
}

pub async fn serve(
    listener: TcpListener,
    router: Router,
    tls: TlsAcceptor,
    shutdown: impl Future<Output = ()>,
) {
    tokio::pin!(shutdown);
    let sem = Arc::new(Semaphore::new(MAX_CONNS));
    let per_ip: Arc<Mutex<HashMap<IpAddr, usize>>> = Arc::new(Mutex::new(HashMap::new()));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mut conns = JoinSet::new();

    loop {
        tokio::select! {
            r = listener.accept() => match r {
                Ok((tcp, peer)) => {
                    while conns.try_join_next().is_some() {}
                    let Ok(permit) = sem.clone().try_acquire_owned() else {
                        debug!(%peer, "global connection cap reached");
                        drop(tcp);
                        continue;
                    };
                    let ip = peer.ip().to_canonical();
                    let Some(ip_guard) = try_enter_ip(&per_ip, ip) else {
                        debug!(%peer, "per-IP connection cap reached");
                        drop(tcp);
                        drop(permit);
                        continue;
                    };
                    let rx = shutdown_rx.clone();
                    let rtr = router.clone();
                    let tls_acc = tls.clone();
                    conns.spawn(async move {
                        let _permit = permit;
                        let _ip_guard = ip_guard;
                        connection(tcp, peer, rtr, tls_acc, rx).await;
                    });
                }
                Err(e) => {
                    warn!("accepting a connection failed: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            _ = &mut shutdown => break,
        }
    }

    let _ = shutdown_tx.send(true);
    let drain = tokio::time::timeout(SHUTDOWN_DRAIN_TIMEOUT, async {
        while conns.join_next().await.is_some() {}
    })
    .await;
    if drain.is_err() {
        conns.abort_all();
        while conns.join_next().await.is_some() {}
    }
}

async fn connection(
    tcp: TcpStream,
    peer: SocketAddr,
    router: Router,
    tls: TlsAcceptor,
    shutdown_rx: watch::Receiver<bool>,
) {
    let _ = tcp.set_nodelay(true);
    let mut first = [0u8; 1];
    match tokio::time::timeout(HANDSHAKE_TIMEOUT, tcp.peek(&mut first)).await {
        Ok(Ok(1..)) => {}
        _ => return,
    }
    if first[0] == 0x16 {
        match tokio::time::timeout(HANDSHAKE_TIMEOUT, tls.accept(tcp)).await {
            Ok(Ok(stream)) => http1(stream, peer, true, router, shutdown_rx).await,
            Ok(Err(e)) => debug!(%peer, "TLS handshake failed: {e}"),
            Err(_) => debug!(%peer, "TLS handshake timed out"),
        }
    } else {
        http1(tcp, peer, false, router, shutdown_rx).await;
    }
}

async fn http1<I>(
    io: I,
    peer: SocketAddr,
    tls: bool,
    router: Router,
    mut shutdown_rx: watch::Receiver<bool>,
) where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let service = router.map_request(move |mut req: Request<Incoming>| {
        req.extensions_mut().insert(ConnectInfo(peer));
        req.extensions_mut().insert(Conn { tls });
        req
    });
    let mut conn = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(30))
        .max_buf_size(MAX_HTTP_HEADER_BUF)
        .serve_connection(TokioIo::new(io), TowerToHyperService::new(service))
        .with_upgrades();
    let mut pinned = Pin::new(&mut conn);
    let res = tokio::select! {
        r = &mut pinned => r,
        _ = async {
            while !*shutdown_rx.borrow_and_update() {
                if shutdown_rx.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        } => {
            pinned.as_mut().graceful_shutdown();
            pinned.await
        }
    };
    if let Err(e) = res {
        debug!(%peer, "HTTP connection ended: {e}");
    }
}
