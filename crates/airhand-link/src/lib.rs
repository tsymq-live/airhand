#[cfg(feature = "client")]
pub mod account;
#[cfg(feature = "account-http")]
pub mod account_http;
#[cfg(feature = "client")]
mod audio;
#[cfg(feature = "client")]
pub mod bypass;
#[cfg(feature = "client")]
mod camera;
#[cfg(feature = "client")]
mod clock;
#[cfg(feature = "console")]
pub mod console;
#[cfg(all(feature = "console", not(target_arch = "wasm32")))]
pub mod hevc;
#[cfg(all(feature = "console", not(target_arch = "wasm32")))]
pub mod hw_abi;
#[cfg(feature = "client")]
pub mod controller;
#[cfg(feature = "client")]
pub mod debug;
#[cfg(feature = "client")]
pub mod direct;
#[cfg(feature = "client")]
pub mod files;
#[cfg(feature = "client")]
pub mod flow;
#[cfg(feature = "client")]
pub mod host;
#[cfg(feature = "client")]
pub mod lanes;
#[cfg(feature = "client")]
pub mod merge;
#[cfg(feature = "client")]
pub mod net;
#[cfg(feature = "client")]
pub mod paths;
#[cfg(feature = "client")]
pub mod port_forward;
#[cfg(feature = "client")]
pub mod probe;
#[cfg(feature = "client")]
mod problem;
#[cfg(feature = "client")]
pub mod proxy;
#[cfg(feature = "client")]
mod queue;
#[cfg(feature = "client")]
pub mod refs;
#[cfg(feature = "client")]
pub mod relay_conn;
#[cfg(feature = "client")]
pub mod secure;
#[cfg(feature = "client")]
pub mod tasks;
#[cfg(feature = "client")]
pub mod transport;
pub mod udp;
pub mod wire;

#[cfg(feature = "client")]
pub use net::{LinkConfig, ServerState};
#[cfg(feature = "client")]
pub use proxy::Socks5Proxy;

#[cfg(all(test, feature = "client"))]
mod tests {
    pub(crate) async fn quic_pair() -> (quinn::Connection, quinn::Connection) {
        use crate::direct::tls::{Cert, SERVER_NAME, client_config, server_config};
        let (server_cert, client_cert) = (Cert::generate().unwrap(), Cert::generate().unwrap());
        let localhost = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
        let server =
            quinn::Endpoint::server(server_config(&server_cert).unwrap(), localhost).unwrap();
        let client = quinn::Endpoint::client(localhost).unwrap();
        let config = client_config(&client_cert, server_cert.fingerprint).unwrap();
        let connecting = client
            .connect_with(config, server.local_addr().unwrap(), SERVER_NAME)
            .unwrap();
        let (c, s) = tokio::join!(connecting, async { server.accept().await.unwrap().await });
        (c.unwrap(), s.unwrap())
    }

    pub(crate) async fn lossy_quic_pair(
        loss: f64,
        delay: std::time::Duration,
    ) -> (
        quinn::Connection,
        quinn::Connection,
        crate::tasks::OwnedTask<()>,
    ) {
        use crate::direct::tls::{Cert, SERVER_NAME, client_config, server_config};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::sync::mpsc;
        use tokio::time::Instant;
        let (server_cert, client_cert) = (Cert::generate().unwrap(), Cert::generate().unwrap());
        let localhost = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
        let endpoint = |server: Option<quinn::ServerConfig>| {
            let socket = crate::udp::bind(localhost, false).unwrap();
            quinn::Endpoint::new(
                quinn::EndpointConfig::default(),
                server,
                socket,
                Arc::new(quinn::TokioRuntime),
            )
            .unwrap()
        };
        let server = endpoint(Some(server_config(&server_cert).unwrap()));
        let server_addr = server.local_addr().unwrap();
        let proxy = Arc::new(
            tokio::net::UdpSocket::from_std({
                let s = crate::udp::bind(localhost, false).unwrap();
                s.set_nonblocking(true).unwrap();
                s
            })
            .unwrap(),
        );
        let proxy_addr = proxy.local_addr().unwrap();
        let lossy = Arc::new(AtomicBool::new(false));
        let queue = move |proxy: Arc<tokio::net::UdpSocket>| {
            let (tx, mut rx) =
                mpsc::unbounded_channel::<(Instant, Vec<u8>, std::net::SocketAddr)>();
            let task = tokio::spawn(async move {
                while let Some((at, packet, to)) = rx.recv().await {
                    tokio::time::sleep_until(at + delay).await;
                    let _ = proxy.send_to(&packet, to).await;
                }
            });
            (tx, task)
        };
        let relay = {
            let (proxy, lossy) = (proxy.clone(), lossy.clone());
            tokio::spawn(async move {
                let (to_server, _up) = queue(proxy.clone());
                let (to_client, _down) = queue(proxy.clone());
                let _tasks = (crate::tasks::OwnedTask(_up), crate::tasks::OwnedTask(_down));
                let mut client_addr = None;
                let mut buf = vec![0u8; 65536];
                let mut seed = 0x2545_f491_4f6c_dd1du64;
                while let Ok((n, from)) = proxy.recv_from(&mut buf).await {
                    let now = Instant::now();
                    if from == server_addr {
                        if let Some(to) = client_addr {
                            let _ = to_client.send((now, buf[..n].to_vec(), to));
                        }
                        continue;
                    }
                    client_addr = Some(from);
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    let roll = (seed >> 11) as f64 / (1u64 << 53) as f64;
                    if !(lossy.load(Ordering::Relaxed) && roll < loss) {
                        let _ = to_server.send((now, buf[..n].to_vec(), server_addr));
                    }
                }
            })
        };
        let client = endpoint(None);
        let config = client_config(&client_cert, server_cert.fingerprint).unwrap();
        let connecting = client
            .connect_with(config, proxy_addr, SERVER_NAME)
            .unwrap();
        let (c, s) = tokio::join!(connecting, async { server.accept().await.unwrap().await });
        lossy.store(true, Ordering::Relaxed);
        (c.unwrap(), s.unwrap(), crate::tasks::OwnedTask(relay))
    }
}
#[cfg(feature = "client")]
pub use problem::Problem;
