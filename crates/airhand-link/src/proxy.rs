//! SOCKS5 UDP ASSOCIATE 代理封装（RFC 1928 / RFC 1929）。
//!
//! 当客户端配置了 SOCKS5 代理且目标中转服务器未在绕过列表时，QUIC 底层通过本模块的
//! [`Socks5UdpSocket`]（实现 [`quinn::AsyncUdpSocket`]）经由代理的 UDP 中继收发数据报。
//! 控制 TCP 连接由 [`Socks5UdpSocket`] 持有直至端点关闭；配置了代理时同时停用直连打洞，
//! 避免原生 UDP 流量绕过代理。

use std::fmt;
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, Runtime, UdpPoller};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::direct::Punch;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// SOCKS5 代理配置（供 QUIC / UDP 中继使用）。
#[derive(Clone, PartialEq, Eq)]
pub struct Socks5Proxy {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl fmt::Debug for Socks5Proxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Socks5Proxy")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("has_auth", &self.username.is_some())
            .finish()
    }
}

/// 完成一次 RFC 1928 / RFC 1929 SOCKS5 握手并发送 `UDP ASSOCIATE`，返回保持存活的 TCP 控制流和代理分配的 UDP 中继地址。
/// 桌面客户端代理测试也会调用此函数验证 UDP ASSOCIATE 是否可用。
pub async fn socks5_udp_associate(proxy: &Socks5Proxy) -> Result<(TcpStream, SocketAddr)> {
    let target = (proxy.host.as_str(), proxy.port);
    let mut tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(target))
        .await
        .map_err(|_| anyhow!("SOCKS5 proxy {}:{} connection timed out", proxy.host, proxy.port))?
        .with_context(|| {
            format!(
                "can't connect to SOCKS5 proxy {}:{}",
                proxy.host, proxy.port
            )
        })?;
    let _ = tcp.set_nodelay(true);
    let tcp_peer = tcp
        .peer_addr()
        .context("SOCKS5 proxy TCP stream missing peer address")?;

    let has_user = proxy
        .username
        .as_deref()
        .is_some_and(|u| !u.is_empty());

    // 1. 认证方法协商
    let greeting: &[u8] = if has_user {
        &[0x05, 0x02, 0x00, 0x02]
    } else {
        &[0x05, 0x01, 0x00]
    };
    tokio::time::timeout(CONNECT_TIMEOUT, async {
        tcp.write_all(greeting).await?;
        let mut method = [0u8; 2];
        tcp.read_exact(&mut method).await?;
        if method[0] != 0x05 {
            bail!("invalid SOCKS5 server version {}", method[0]);
        }
        match method[1] {
            0x00 => {}
            0x02 => {
                let user = proxy.username.as_deref().unwrap_or("");
                let pass = proxy.password.as_deref().unwrap_or("");
                let ub = user.as_bytes();
                let pb = pass.as_bytes();
                if ub.len() > 255 || pb.len() > 255 {
                    bail!("SOCKS5 username/password exceeds 255 bytes");
                }
                let mut auth = Vec::with_capacity(3 + ub.len() + pb.len());
                auth.push(0x01);
                auth.push(ub.len() as u8);
                auth.extend_from_slice(ub);
                auth.push(pb.len() as u8);
                auth.extend_from_slice(pb);
                tcp.write_all(&auth).await?;
                let mut status = [0u8; 2];
                tcp.read_exact(&mut status).await?;
                if status[1] != 0x00 {
                    bail!("SOCKS5 username/password authentication rejected");
                }
            }
            0xff => bail!("SOCKS5 proxy has no acceptable authentication method"),
            other => bail!("SOCKS5 proxy selected unsupported auth method {other:#x}"),
        }

        // 2. UDP ASSOCIATE（地址填未指定 0.0.0.0:0 / [::]:0）
        let req: Vec<u8> = if tcp_peer.is_ipv6() {
            let mut r = vec![0x05, 0x03, 0x00, 0x04];
            r.extend_from_slice(&[0u8; 16]);
            r.extend_from_slice(&0u16.to_be_bytes());
            r
        } else {
            vec![0x05, 0x03, 0x00, 0x01, 0, 0, 0, 0, 0, 0]
        };
        tcp.write_all(&req).await?;

        let mut head = [0u8; 4];
        tcp.read_exact(&mut head).await?;
        if head[0] != 0x05 {
            bail!("invalid SOCKS5 UDP ASSOCIATE reply version {}", head[0]);
        }
        if head[1] != 0x00 {
            bail!("SOCKS5 UDP ASSOCIATE failed (reply code {:#x})", head[1]);
        }
        let mut ip = match head[3] {
            0x01 => {
                let mut b = [0u8; 4];
                tcp.read_exact(&mut b).await?;
                IpAddr::V4(Ipv4Addr::from(b))
            }
            0x04 => {
                let mut b = [0u8; 16];
                tcp.read_exact(&mut b).await?;
                IpAddr::V6(Ipv6Addr::from(b))
            }
            0x03 => {
                let mut len = [0u8; 1];
                tcp.read_exact(&mut len).await?;
                let mut host_bytes = vec![0u8; len[0] as usize];
                tcp.read_exact(&mut host_bytes).await?;
                let host = String::from_utf8(host_bytes)
                    .context("SOCKS5 BND.ADDR domain is not valid UTF-8")?;
                tokio::net::lookup_host((host.as_str(), 0))
                    .await?
                    .next()
                    .map(|a| a.ip())
                    .ok_or_else(|| anyhow!("SOCKS5 BND.ADDR domain {host:?} resolved to no IP"))?
            }
            atyp => bail!("unsupported SOCKS5 BND ATYP {atyp:#x}"),
        };
        let mut port_buf = [0u8; 2];
        tcp.read_exact(&mut port_buf).await?;
        let port = u16::from_be_bytes(port_buf);
        if port == 0 {
            bail!("SOCKS5 UDP ASSOCIATE returned port 0");
        }
        if ip.is_unspecified() {
            ip = tcp_peer.ip();
        }
        Ok((tcp, SocketAddr::new(ip, port)))
    })
    .await
    .map_err(|_| anyhow!("SOCKS5 handshake with {}:{} timed out", proxy.host, proxy.port))?
}

/// 通过 SOCKS5 UDP ASSOCIATE 转发的 QUIC socket（实现 [`AsyncUdpSocket`]）。
#[derive(Debug)]
struct Socks5UdpSocket {
    inner: Arc<dyn AsyncUdpSocket>,
    /// 保持 TCP 控制流存活，Drop 时代理可回收 UDP ASSOCIATE 映射
    _control: TcpStream,
    /// 发给代理服务器 UDP 中继端口的目标地址（与 inner 地址族一致）
    relay_target: SocketAddr,
    /// quinn 看到的本地地址（决定 Endpoint::ipv6；必要时对 IPv4 对端映射为 IPv6）
    reported_local: SocketAddr,
    report_ipv6: bool,
}

impl Socks5UdpSocket {
    fn encode_header(dst: SocketAddr, out: &mut Vec<u8>) {
        let canonical = match dst {
            SocketAddr::V6(v6) if v6.ip().to_ipv4_mapped().is_some() => {
                SocketAddr::V4(SocketAddrV4::new(v6.ip().to_ipv4_mapped().unwrap(), v6.port()))
            }
            other => other,
        };
        // RSV (2) + FRAG (1)
        out.extend_from_slice(&[0x00, 0x00, 0x00]);
        match canonical {
            SocketAddr::V4(v4) => {
                out.push(0x01);
                out.extend_from_slice(&v4.ip().octets());
                out.extend_from_slice(&v4.port().to_be_bytes());
            }
            SocketAddr::V6(v6) => {
                out.push(0x04);
                out.extend_from_slice(&v6.ip().octets());
                out.extend_from_slice(&v6.port().to_be_bytes());
            }
        }
    }

    /// 解析并剥离 SOCKS5 UDP 头，返回 `(原始发送方地址, payload 起始偏移)`。
    fn parse_header(pkt: &[u8]) -> Option<(SocketAddr, usize)> {
        if pkt.len() < 10 {
            return None;
        }
        // RSV 必须为 0，不支持分片包（FRAG != 0 丢弃）
        if pkt[0] != 0 || pkt[1] != 0 || pkt[2] != 0 {
            return None;
        }
        let (ip, port_off) = match pkt[3] {
            0x01 => {
                if pkt.len() < 10 {
                    return None;
                }
                let b: [u8; 4] = pkt[4..8].try_into().ok()?;
                (IpAddr::V4(Ipv4Addr::from(b)), 8)
            }
            0x04 => {
                if pkt.len() < 22 {
                    return None;
                }
                let b: [u8; 16] = pkt[4..20].try_into().ok()?;
                (IpAddr::V6(Ipv6Addr::from(b)), 20)
            }
            0x03 => {
                let dlen = *pkt.get(4)? as usize;
                let end = 5 + dlen;
                if pkt.len() < end + 2 {
                    return None;
                }
                let host = std::str::from_utf8(&pkt[5..end]).ok()?;
                let ip: IpAddr = host.parse().ok()?;
                (ip, end)
            }
            _ => return None,
        };
        let port = u16::from_be_bytes([pkt[port_off], pkt[port_off + 1]]);
        Some((SocketAddr::new(ip, port), port_off + 2))
    }
}

impl AsyncUdpSocket for Socks5UdpSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.inner.clone().create_io_poller()
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        let mut buf = Vec::with_capacity(22 + transmit.contents.len());
        Self::encode_header(transmit.destination, &mut buf);
        buf.extend_from_slice(transmit.contents);
        self.inner.try_send(&Transmit {
            destination: self.relay_target,
            ecn: transmit.ecn,
            contents: &buf,
            segment_size: None,
            src_ip: None,
        })
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        loop {
            match self.inner.poll_recv(cx, bufs, meta) {
                Poll::Ready(Ok(count)) => {
                    let mut kept = 0usize;
                    for i in 0..count {
                        let total = meta[i].len.min(bufs[i].len());
                        let parsed = Self::parse_header(&bufs[i][..total]);
                        let Some((mut src, off)) = parsed else {
                            continue;
                        };
                        let payload_len = total - off;
                        if payload_len == 0 {
                            continue;
                        }
                        if kept != i {
                            // 将有效负载写到目标槽位
                            let (dst_slice, src_slice) = if kept < i {
                                let (left, right) = bufs.split_at_mut(i);
                                (&mut left[kept][..payload_len], &right[0][off..total])
                            } else {
                                unreachable!()
                            };
                            dst_slice.copy_from_slice(src_slice);
                        } else {
                            bufs[kept].copy_within(off..total, 0);
                        }
                        if self.report_ipv6 {
                            if let SocketAddr::V4(v4) = src {
                                src = SocketAddr::V6(SocketAddrV6::new(
                                    v4.ip().to_ipv6_mapped(),
                                    v4.port(),
                                    0,
                                    0,
                                ));
                            }
                        } else if let SocketAddr::V6(v6) = src
                            && let Some(v4) = v6.ip().to_ipv4_mapped()
                        {
                            src = SocketAddr::V4(SocketAddrV4::new(v4, v6.port()));
                        }
                        meta[kept] = RecvMeta {
                            addr: src,
                            len: payload_len,
                            stride: payload_len,
                            ecn: meta[i].ecn,
                            dst_ip: None,
                        };
                        kept += 1;
                    }
                    if kept > 0 {
                        return Poll::Ready(Ok(kept));
                    }
                    // 所有收到的包都无效：继续读下一批直到 Pending 或有效数据到来
                }
                other => return other,
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.reported_local)
    }

    fn max_transmit_segments(&self) -> usize {
        1
    }

    fn max_receive_segments(&self) -> usize {
        1
    }

    fn may_fragment(&self) -> bool {
        false
    }
}

/// 绑定一个经由 SOCKS5 代理收发的 QUIC UDP socket（停用直连打洞）。
pub(crate) async fn bind_socks5(
    proxy: &Socks5Proxy,
    peer: SocketAddr,
) -> Result<(Arc<dyn AsyncUdpSocket>, Punch, Arc<dyn Runtime>)> {
    let runtime = quinn::default_runtime()
        .ok_or_else(|| io::Error::other("no async runtime found"))?;
    let (tcp, relay_addr) = socks5_udp_associate(proxy).await?;

    let bind_addr: SocketAddr = if relay_addr.is_ipv6() {
        (Ipv6Addr::UNSPECIFIED, 0).into()
    } else {
        (Ipv4Addr::UNSPECIFIED, 0).into()
    };
    let udp = crate::udp::bind(bind_addr, false)
        .context("can't bind local UDP socket for SOCKS5 relay")?;
    let inner = runtime.wrap_udp_socket(udp)?;
    let inner_local = inner.local_addr()?;

    let report_ipv6 = relay_addr.is_ipv6() || peer.is_ipv6();
    let reported_local = if report_ipv6 && !inner_local.is_ipv6() {
        SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::UNSPECIFIED,
            inner_local.port(),
            0,
            0,
        ))
    } else {
        inner_local
    };

    let sock = Arc::new(Socks5UdpSocket {
        inner,
        _control: tcp,
        relay_target: relay_addr,
        reported_local,
        report_ipv6,
    });
    Ok((sock, Punch::noop(), runtime))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::poll_fn;
    use tokio::net::{TcpListener, UdpSocket};

    async fn spawn_mock_socks5(
        require_auth: Option<(&'static str, &'static str)>,
        zero_bnd_addr: bool,
    ) -> (SocketAddr, SocketAddr, tokio::task::JoinHandle<()>) {
        let tcp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = tcp_listener.local_addr().unwrap();
        let relay_udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let relay_addr = relay_udp.local_addr().unwrap();

        let target_udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target_addr = target_udp.local_addr().unwrap();

        let handle = tokio::spawn(async move {
            let (mut stream, _) = tcp_listener.accept().await.unwrap();
            let mut g = [0u8; 2];
            stream.read_exact(&mut g).await.unwrap();
            let mut methods = vec![0u8; g[1] as usize];
            stream.read_exact(&mut methods).await.unwrap();
            if let Some((expected_user, expected_pass)) = require_auth {
                assert!(methods.contains(&0x02));
                stream.write_all(&[0x05, 0x02]).await.unwrap();
                let mut hdr = [0u8; 2];
                stream.read_exact(&mut hdr).await.unwrap();
                let mut u = vec![0u8; hdr[1] as usize];
                stream.read_exact(&mut u).await.unwrap();
                let mut plen = [0u8; 1];
                stream.read_exact(&mut plen).await.unwrap();
                let mut p = vec![0u8; plen[0] as usize];
                stream.read_exact(&mut p).await.unwrap();
                if u == expected_user.as_bytes() && p == expected_pass.as_bytes() {
                    stream.write_all(&[0x01, 0x00]).await.unwrap();
                } else {
                    stream.write_all(&[0x01, 0x01]).await.unwrap();
                    return;
                }
            } else {
                stream.write_all(&[0x05, 0x00]).await.unwrap();
            }

            let mut req = [0u8; 10];
            stream.read_exact(&mut req).await.unwrap();
            assert_eq!(req[0..3], [0x05, 0x03, 0x00]);
            let ip_bytes = if zero_bnd_addr {
                [0, 0, 0, 0]
            } else {
                match relay_addr {
                    SocketAddr::V4(v4) => v4.ip().octets(),
                    _ => unreachable!(),
                }
            };
            let mut rep = vec![0x05, 0x00, 0x00, 0x01];
            rep.extend_from_slice(&ip_bytes);
            rep.extend_from_slice(&relay_addr.port().to_be_bytes());
            stream.write_all(&rep).await.unwrap();

            // UDP relay echo loop: forward SOCKS5 payload to target, echo back wrapped
            let mut rbuf = [0u8; 2048];
            let (n, client_udp) = relay_udp.recv_from(&mut rbuf).await.unwrap();
            let (dst, off) = Socks5UdpSocket::parse_header(&rbuf[..n]).unwrap();
            target_udp.send_to(&rbuf[off..n], dst).await.unwrap();

            let mut tbuf = [0u8; 2048];
            let (tn, from_target) = target_udp.recv_from(&mut tbuf).await.unwrap();
            let mut echoed = b"echo:".to_vec();
            echoed.extend_from_slice(&tbuf[..tn]);
            target_udp.send_to(&echoed, relay_addr).await.unwrap();

            let (rn, _) = relay_udp.recv_from(&mut rbuf).await.unwrap();
            let mut back = Vec::new();
            Socks5UdpSocket::encode_header(from_target, &mut back);
            back.extend_from_slice(&rbuf[..rn]);
            relay_udp.send_to(&back, client_udp).await.unwrap();

            // Hold control TCP open until client drops it
            let mut sink = [0u8; 16];
            let _ = stream.read(&mut sink).await;
        });

        (proxy_addr, target_addr, handle)
    }

    #[tokio::test]
    async fn socks5_udp_associate_roundtrip_with_zero_bnd_and_auth() {
        let (proxy_addr, target_addr, _h) =
            spawn_mock_socks5(Some(("alice", "s3cr3t")), true).await;
        let cfg = Socks5Proxy {
            host: proxy_addr.ip().to_string(),
            port: proxy_addr.port(),
            username: Some("alice".into()),
            password: Some("s3cr3t".into()),
        };
        let (sock, _punch, _rt) = bind_socks5(&cfg, target_addr).await.unwrap();
        assert_eq!(sock.max_transmit_segments(), 1);
        assert_eq!(sock.max_receive_segments(), 1);
        assert!(!sock.may_fragment());

        let mut poller = sock.clone().create_io_poller();
        let tx = Transmit {
            destination: target_addr,
            ecn: None,
            contents: b"hello-quic",
            segment_size: None,
            src_ip: None,
        };
        loop {
            match sock.try_send(&tx) {
                Ok(()) => break,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    poll_fn(|cx| poller.as_mut().poll_writable(cx))
                        .await
                        .unwrap();
                }
                Err(e) => panic!("unexpected try_send error: {e}"),
            }
        }

        let mut buf = vec![0u8; 2048];
        let mut meta = [RecvMeta::default()];
        let count = poll_fn(|cx| {
            let mut iov = [IoSliceMut::new(&mut buf)];
            sock.poll_recv(cx, &mut iov, &mut meta)
        })
        .await
        .unwrap();

        assert_eq!(count, 1);
        assert_eq!(meta[0].addr, target_addr);
        assert_eq!(&buf[..meta[0].len], b"echo:hello-quic");
    }

    #[tokio::test]
    async fn socks5_auth_failure_returns_error() {
        let (proxy_addr, target_addr, _h) =
            spawn_mock_socks5(Some(("alice", "s3cr3t")), false).await;
        let cfg = Socks5Proxy {
            host: proxy_addr.ip().to_string(),
            port: proxy_addr.port(),
            username: Some("alice".into()),
            password: Some("wrong".into()),
        };
        let err = bind_socks5(&cfg, target_addr).await.unwrap_err();
        assert!(err.to_string().contains("authentication rejected"));
    }
}
