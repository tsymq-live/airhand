use std::collections::HashMap;
use std::fmt;
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use airhand_proto::probe::{PROBE_LEN, ProbePacket, REFLEX_LEN, ReflexPacket};
use anyhow::{Context as _, Result};
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, Endpoint, EndpointConfig, ServerConfig, UdpPoller};

const MAX_PROBES_PER_SEC: u8 = 30;
const RATE_TABLE_MAX: usize = 4096;

fn prefix_key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V4(v4) => IpAddr::V4(v4),
        IpAddr::V6(v6) => {
            let masked = u128::from_be_bytes(v6.octets()) & (!0u128 << 64);
            IpAddr::V6(Ipv6Addr::from(masked))
        }
    }
}

struct ProbeRateState {
    table: HashMap<IpAddr, (Instant, u8)>,
    last_prune: Instant,
}

struct ProbeMuxUdpSocket {
    inner: Arc<dyn AsyncUdpSocket>,
    rate: Mutex<ProbeRateState>,
}

impl fmt::Debug for ProbeMuxUdpSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProbeMuxUdpSocket").finish()
    }
}

impl ProbeMuxUdpSocket {
    fn new(inner: Arc<dyn AsyncUdpSocket>) -> Self {
        Self {
            inner,
            rate: Mutex::new(ProbeRateState {
                table: HashMap::new(),
                last_prune: Instant::now(),
            }),
        }
    }

    fn allow_probe(&self, ip: IpAddr) -> bool {
        let key = prefix_key(ip);
        let now = Instant::now();
        let mut state = self.rate.lock().unwrap();
        if !state.table.contains_key(&key) && state.table.len() >= RATE_TABLE_MAX {
            if now.saturating_duration_since(state.last_prune) >= Duration::from_secs(1) {
                state.last_prune = now;
                state.table.retain(|_, (since, _)| {
                    now.saturating_duration_since(*since) < Duration::from_secs(2)
                });
            }
            if state.table.len() >= RATE_TABLE_MAX {
                return false;
            }
        }
        let entry = state.table.entry(key).or_insert((now, 0));
        if now.saturating_duration_since(entry.0) >= Duration::from_secs(1) {
            *entry = (now, 1);
            true
        } else if entry.1 < MAX_PROBES_PER_SEC {
            entry.1 += 1;
            true
        } else {
            false
        }
    }
}

impl AsyncUdpSocket for ProbeMuxUdpSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.inner.clone().create_io_poller()
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        self.inner.try_send(transmit)
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        loop {
            let n = match self.inner.poll_recv(cx, bufs, meta) {
                Poll::Ready(Ok(n)) => n,
                other => return other,
            };
            let mut kept = 0usize;
            for i in 0..n {
                let len = meta[i].len;
                let stride_ok = meta[i].stride == 0 || meta[i].stride >= len;
                if stride_ok
                    && len == PROBE_LEN
                    && let Some(resp) = ProbePacket::make_response(&bufs[i][..PROBE_LEN])
                {
                    if self.allow_probe(meta[i].addr.ip()) {
                        let _ = self.inner.try_send(&Transmit {
                            destination: meta[i].addr,
                            ecn: None,
                            contents: &resp,
                            segment_size: None,
                            src_ip: meta[i].dst_ip,
                        });
                    }
                    continue;
                }
                if stride_ok
                    && len == REFLEX_LEN
                    && let Some(nonce) = ReflexPacket::decode_request(&bufs[i][..REFLEX_LEN])
                {
                    if self.allow_probe(meta[i].addr.ip()) {
                        let resp = ReflexPacket::encode_response(nonce, meta[i].addr);
                        let _ = self.inner.try_send(&Transmit {
                            destination: meta[i].addr,
                            ecn: None,
                            contents: &resp,
                            segment_size: None,
                            src_ip: meta[i].dst_ip,
                        });
                    }
                    continue;
                }
                if kept != i {
                    let (left, right) = bufs.split_at_mut(i);
                    left[kept][..len].copy_from_slice(&right[0][..len]);
                    meta.swap(kept, i);
                }
                kept += 1;
            }
            if kept > 0 {
                return Poll::Ready(Ok(kept));
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn max_transmit_segments(&self) -> usize {
        self.inner.max_transmit_segments()
    }

    fn max_receive_segments(&self) -> usize {
        self.inner.max_receive_segments()
    }

    fn may_fragment(&self) -> bool {
        self.inner.may_fragment()
    }
}

pub fn bind_endpoint(listen: SocketAddr, server_cfg: ServerConfig) -> Result<Endpoint> {
    let std_sock = airhand_link::udp::bind(listen, false)
        .with_context(|| format!("can't listen on {listen}"))?;
    let runtime = quinn::default_runtime().context("no async runtime")?;
    let wrapped = Arc::new(ProbeMuxUdpSocket::new(runtime.wrap_udp_socket(std_sock)?));
    Endpoint::new_with_abstract_socket(
        EndpointConfig::default(),
        Some(server_cfg),
        wrapped,
        runtime,
    )
    .with_context(|| format!("can't create QUIC endpoint on {listen}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_proto::ALPN;
    use airhand_proto::probe::FLAG_RESP;
    use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
    use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
    use tokio::net::UdpSocket;
    use tokio::time::timeout;

    fn test_server_config() -> (ServerConfig, CertificateDer<'static>) {
        let ck = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let cert = CertificateDer::from(ck.cert.der().to_vec());
        let key = PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der());
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.clone()], key.into())
            .unwrap();
        tls.alpn_protocols = vec![ALPN.to_vec()];
        (
            ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls).unwrap())),
            cert,
        )
    }

    #[tokio::test]
    async fn echoes_probe_packets_and_enforces_rate_limit_while_quic_works() {
        let (srv_cfg, cert) = test_server_config();
        let ep = bind_endpoint("127.0.0.1:0".parse().unwrap(), srv_cfg).unwrap();
        let addr = ep.local_addr().unwrap();

        let accept_ep = ep.clone();
        let accept_task = tokio::spawn(async move {
            let inc = accept_ep.accept().await.unwrap();
            let _conn = inc.await.unwrap();
        });

        let client_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client_local = client_sock.local_addr().unwrap();
        client_sock.connect(addr).await.unwrap();

        let mut buf = [0u8; 64];
        let reflex_req = ReflexPacket::encode_request(0x1234_5678);
        client_sock.send(&reflex_req).await.unwrap();
        let n = timeout(Duration::from_millis(200), client_sock.recv(&mut buf))
            .await
            .unwrap()
            .unwrap();
        let (got_nonce, got_addr) = ReflexPacket::decode_response(&buf[..n]).unwrap();
        assert_eq!(got_nonce, 0x1234_5678);
        assert_eq!(got_addr, client_local);

        let mut received = 0usize;
        for i in 0..35u64 {
            let req = ProbePacket::request(100 + i, 555 + i).encode();
            client_sock.send(&req).await.unwrap();
            if let Ok(Ok(n)) = timeout(Duration::from_millis(80), client_sock.recv(&mut buf)).await
            {
                let resp = ProbePacket::decode(&buf[..n]).unwrap();
                assert_eq!(resp.flags, FLAG_RESP);
                assert_eq!(resp.nonce, 100 + i);
                received += 1;
            }
        }
        assert_eq!(received, (MAX_PROBES_PER_SEC - 1) as usize);

        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert).unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut client_tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        client_tls.alpn_protocols = vec![ALPN.to_vec()];
        let client_cfg =
            quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(client_tls).unwrap()));
        let mut client_ep = Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        client_ep.set_default_client_config(client_cfg);
        let conn = timeout(
            Duration::from_secs(3),
            client_ep.connect(addr, "localhost").unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
        conn.close(0u32.into(), b"done");
        accept_task.await.unwrap();
    }

    #[test]
    fn probe_rate_table_enforces_hard_cap() {
        use std::pin::Pin;
        use std::task::{Context as TaskCtx, Poll};

        #[derive(Debug)]
        struct DummySock;
        impl AsyncUdpSocket for DummySock {
            fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
                unimplemented!()
            }
            fn try_send(&self, _transmit: &Transmit) -> io::Result<()> {
                Ok(())
            }
            fn poll_recv(
                &self,
                _cx: &mut TaskCtx,
                _bufs: &mut [IoSliceMut<'_>],
                _meta: &mut [RecvMeta],
            ) -> Poll<io::Result<usize>> {
                Poll::Pending
            }
            fn local_addr(&self) -> io::Result<SocketAddr> {
                Ok("127.0.0.1:0".parse().unwrap())
            }
        }

        let mux = ProbeMuxUdpSocket::new(Arc::new(DummySock));
        for i in 0..RATE_TABLE_MAX {
            let ip = IpAddr::from([10, ((i >> 16) & 0xff) as u8, ((i >> 8) & 0xff) as u8, (i & 0xff) as u8]);
            assert!(mux.allow_probe(ip), "expected entry {i} within cap to succeed");
        }
        let overflow_ip = IpAddr::from([11, 0, 0, 1]);
        assert!(!mux.allow_probe(overflow_ip), "new IP past RATE_TABLE_MAX must be rejected");
        assert_eq!(mux.rate.lock().unwrap().table.len(), RATE_TABLE_MAX);
        // Existing entries continue to work.
        assert!(mux.allow_probe(IpAddr::from([10, 0, 0, 1])));
    }
}
