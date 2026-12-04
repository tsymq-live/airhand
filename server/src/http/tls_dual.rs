//! 单端口 HTTP / HTTPS 双协议服务。
//!
//! 和 `web` 模块一致：在 TCP accept 之后先 peek 首字节，TLS ClientHello 固定以 `0x16`
//! 开头——命中走 TLS + HTTP/1.1，否则走明文 HTTP/1.1（供反代或本机明文探活使用）。

use std::future::Future;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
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

/// 注入到每个 HTTP 请求扩展里的连接元信息。
#[derive(Clone, Copy, Debug)]
pub struct Conn {
    pub tls: bool,
}

const MAX_CONCURRENT_HTTP_CONNS: usize = 2048;

/// 复用已加载的 QUIC 证书构建 HTTP TLS acceptor。
pub fn tls_acceptor_from_cert(cert: &LoadedCert) -> Result<TlsAcceptor> {
    build_acceptor(cert.chain.clone(), cert.key.clone_key())
}

/// 从独立的 HTTPS 证书路径加载 TLS acceptor（不存在时自动生成自签名证书）。
pub fn load_tls_acceptor(
    cert_path: &Path,
    key_path: &Path,
    names: &[String],
) -> Result<TlsAcceptor> {
    if !cert_path.exists() || !key_path.exists() {
        let loaded = tls::load_or_generate(cert_path, key_path, names)?;
        return tls_acceptor_from_cert(&loaded);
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
    build_acceptor(chain, key)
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

/// 启动 HTTP / HTTPS 同端口监听，直到 `shutdown` future 就绪。
pub async fn serve(
    listener: TcpListener,
    router: Router,
    tls: TlsAcceptor,
    shutdown: impl Future<Output = ()>,
) {
    let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_HTTP_CONNS));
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
                let router = router.clone();
                let tls = tls.clone();
                tokio::spawn(async move {
                    let _permit = permit;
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
    if let Err(e) = builder
        .serve_connection(TokioIo::new(io), svc)
        .with_upgrades()
        .await
    {
        debug!("HTTP connection error from {peer}: {e}");
    }
}
