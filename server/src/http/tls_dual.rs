use std::collections::HashMap;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::ConnectInfo;
use axum::http::Request;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt as _;
use tracing::{debug, warn};

use crate::tls::{self, LoadedCert};

#[derive(Clone, Copy, Debug)]
pub struct Conn {
    pub tls: bool,
}

const MAX_CONCURRENT_HTTP_CONNS: usize = 2048;
const MAX_CONCURRENT_HTTP_CONNS_PER_IP: usize = 64;

#[cfg_attr(not(test), allow(dead_code))]
pub fn tls_acceptor_from_cert(cert: &LoadedCert) -> Result<TlsAcceptor> {
    build_acceptor(cert.chain.clone(), cert.key.clone_key())
}

pub fn load_tls_acceptor_with_fp(
    cert_path: &Path,
    key_path: &Path,
    names: &[String],
) -> Result<(TlsAcceptor, String)> {
    if !cert_path.exists() || !key_path.exists() {
        let loaded = tls::load_or_generate(cert_path, key_path, names)?;
        let fp = tls::fingerprint(&loaded.chain[0]);
        let acceptor = build_acceptor(loaded.chain, loaded.key)?;
        return Ok((acceptor, fp));
    }
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert_path)
        .with_context(|| format!("can't read HTTP certificate: {}", cert_path.display()))?
        .collect::<Result<_, _>>()
        .context("can't parse HTTP certificate")?;
    anyhow::ensure!(
        !chain.is_empty(),
        "the HTTP certificate file is empty: {}",
        cert_path.display()
    );
    let key = PrivateKeyDer::from_pem_file(key_path)
        .with_context(|| format!("can't read HTTP private key: {}", key_path.display()))?;
    let fp = tls::fingerprint(&chain[0]);
    Ok((build_acceptor(chain, key)?, fp))
}

fn build_acceptor(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<TlsAcceptor> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .context("the HTTP certificate and private key don't match")?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

struct IpConnGuard {
    ip: IpAddr,
    counts: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

impl IpConnGuard {
    fn try_acquire(counts: &Arc<Mutex<HashMap<IpAddr, usize>>>, ip: IpAddr) -> Option<Self> {
        let key = ip.to_canonical();
        let mut g = counts.lock().unwrap();
        let cur = g.get(&key).copied().unwrap_or(0);
        if cur >= MAX_CONCURRENT_HTTP_CONNS_PER_IP {
            return None;
        }
        g.insert(key, cur + 1);
        Some(Self {
            ip: key,
            counts: counts.clone(),
        })
    }
}

impl Drop for IpConnGuard {
    fn drop(&mut self) {
        let mut g = self.counts.lock().unwrap();
        if let Some(c) = g.get_mut(&self.ip) {
            if *c <= 1 {
                g.remove(&self.ip);
            } else {
                *c -= 1;
            }
        }
    }
}

pub async fn serve(
    listener: TcpListener,
    router: Router,
    tls: TlsAcceptor,
    shutdown: impl Future<Output = ()>,
) {
    let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_HTTP_CONNS));
    let ip_counts = Arc::new(Mutex::new(HashMap::new()));
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, peer) = match accepted {
                    Ok(pair) => pair,
                    Err(e) => {
                        warn!("HTTP accept error: {e}");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                };
                let Ok(permit) = permits.clone().try_acquire_owned() else {
                    debug!("dropping HTTP connection from {peer}: concurrency limit reached");
                    drop(stream);
                    continue;
                };
                let Some(ip_guard) = IpConnGuard::try_acquire(&ip_counts, peer.ip()) else {
                    debug!("dropping HTTP connection from {peer}: per-IP concurrency limit reached");
                    drop(stream);
                    continue;
                };
                let router = router.clone();
                let tls = tls.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let _ip_guard = ip_guard;
                    handle_conn(stream, peer, router, tls).await;
                });
            }
            _ = &mut shutdown => {
                break;
            }
        }
    }
}

async fn handle_conn(stream: TcpStream, peer: SocketAddr, router: Router, tls: TlsAcceptor) {
    let _ = stream.set_nodelay(true);
    let mut first = [0u8; 1];
    match tokio::time::timeout(Duration::from_secs(5), stream.peek(&mut first)).await {
        Ok(Ok(1)) => {}
        Ok(Ok(_)) => return,
        Ok(Err(e)) => {
            debug!("HTTP peek failed from {peer}: {e}");
            return;
        }
        Err(_) => {
            debug!("HTTP peek timed out from {peer}");
            return;
        }
    }

    if first[0] == 0x16 {
        let tls_stream =
            match tokio::time::timeout(Duration::from_secs(10), tls.accept(stream)).await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    debug!("HTTPS TLS handshake failed from {peer}: {e}");
                    return;
                }
                Err(_) => {
                    debug!("HTTPS TLS handshake timed out from {peer}");
                    return;
                }
            };
        serve_io(tls_stream, peer, router, true).await;
    } else {
        serve_io(stream, peer, router, false).await;
    }
}

async fn serve_io<IO>(io: IO, peer: SocketAddr, router: Router, tls: bool)
where
    IO: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let svc = router.map_request(move |mut req: Request<Incoming>| {
        req.extensions_mut().insert(ConnectInfo(peer));
        req.extensions_mut().insert(Conn { tls });
        req
    });
    let svc = TowerToHyperService::new(svc);
    let mut builder = http1::Builder::new();
    builder.timer(hyper_util::rt::TokioTimer::new());
    builder.header_read_timeout(Duration::from_secs(15));
    builder.max_buf_size(64 * 1024);
    if let Err(e) = builder
        .serve_connection(TokioIo::new(io), svc)
        .with_upgrades()
        .await
    {
        debug!("HTTP connection error from {peer}: {e}");
    }
}
