use std::collections::HashSet;
use std::future::poll_fn;
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use airhand_proto::probe::{PROBE_LEN, PROBE_MAGIC};
use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, Connection, Endpoint, EndpointConfig, RecvStream};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tracing::debug;

use super::Punch;
use super::punch::{PUNCH_MAGIC, PunchKind, PunchPacket, birthday_ports_for_peer};
use super::tls::{self, Cert};

pub(crate) const BIRTHDAY_SPRAY_PORTS: usize = 256;
pub(crate) const BIRTHDAY_AUX_SOCKETS: usize = 96;

const PASS2_DELAY: Duration = Duration::from_millis(450);
const SPRAY_PASS_GAP: Duration = Duration::from_millis(400);
const SPRAY_CHUNK: usize = 32;
const SPRAY_CHUNK_GAP: Duration = Duration::from_millis(8);
const AUX_CHUNK: usize = 16;
const AUX_CHUNK_GAP: Duration = Duration::from_millis(6);
const QUIC_HANDSHAKE_BUDGET: Duration = Duration::from_secs(3);
const READY_GAP: Duration = Duration::from_millis(25);
const MAX_READS_PER_SOCKET_POLL: usize = 8;

pub(crate) async fn spray_ports(
    punch: &Punch,
    peer_ip: IpAddr,
    token: [u8; 16],
    avoid: &HashSet<u16>,
    peer_hint_ports: &[u16],
) {
    if !punch.is_active() {
        return;
    }
    #[cfg(test)]
    let range = punch.aux_spawner().and_then(|s| s.spray_range());
    #[cfg(not(test))]
    let range = None;

    let ports = birthday_ports_for_peer(BIRTHDAY_SPRAY_PORTS, avoid, range, peer_hint_ports);
    if ports.is_empty() {
        return;
    }

    for pass in 0..2 {
        for chunk in ports.chunks(SPRAY_CHUNK) {
            for &port in chunk {
                let pkt = PunchPacket::ping(token, rand::random());
                punch.send_punch(SocketAddr::new(peer_ip, port), &pkt);
            }
            tokio::time::sleep(SPRAY_CHUNK_GAP).await;
        }
        if pass == 0 {
            tokio::time::sleep(SPRAY_PASS_GAP).await;
        }
    }
}

pub(crate) async fn controller_probe(
    punch: &Punch,
    peer: SocketAddr,
    token: [u8; 16],
    cert: &Cert,
    host_fp: [u8; 32],
    timeout: Duration,
) -> Option<(Connection, Endpoint)> {
    let peer = super::canonical(peer);
    let mut socks = bind_aux_sockets(punch, peer, BIRTHDAY_AUX_SOCKETS);
    if socks.is_empty() {
        return None;
    }
    let ping = PunchPacket::ping(token, rand::random());
    let (ping_buf, ping_len) = ping.encode();
    let ping_bytes = &ping_buf[..ping_len];

    let probe_budget = timeout
        .saturating_sub(QUIC_HANDSHAKE_BUDGET)
        .max(Duration::from_millis(2500));
    let (win, from, hit_kind, nonce) =
        probe_for_hit(&mut socks, peer, ping_bytes, token, probe_budget).await?;
    drop(socks);

    if hit_kind == PunchKind::Ping {
        let pong = PunchPacket::pong(token, nonce, from);
        let (pong_buf, pong_len) = pong.encode();
        send_on_sock(&win, from, &pong_buf[..pong_len]);
    }

    let cfg = tls::client_config(cert, host_fp).ok()?;
    let runtime = quinn::default_runtime()?;
    let wrapped = super::socket::wrap_plain(win);
    let endpoint = Endpoint::new_with_abstract_socket(
        EndpointConfig::default(),
        None,
        wrapped,
        runtime,
    )
    .ok()?;
    let dial = if from.port() != 0 { from } else { peer };
    let connecting = endpoint.connect_with(cfg, dial, tls::SERVER_NAME).ok()?;
    let conn = tokio::time::timeout(QUIC_HANDSHAKE_BUDGET, connecting)
        .await
        .ok()
        .and_then(Result::ok)?;
    Some((conn, endpoint))
}

pub(crate) async fn host_probe(
    punch: &Punch,
    peer: SocketAddr,
    token: [u8; 16],
    cert: &Cert,
    ctrl_fp: [u8; 32],
    timeout: Duration,
) -> Option<(Connection, RecvStream, Endpoint)> {
    let peer = super::canonical(peer);
    let mut socks = bind_aux_sockets(punch, peer, BIRTHDAY_AUX_SOCKETS);
    if socks.is_empty() {
        return None;
    }
    let aux_ping = PunchPacket::aux_ping(token, rand::random());
    let (ping_buf, ping_len) = aux_ping.encode();
    let ping_bytes = &ping_buf[..ping_len];

    let probe_budget = timeout
        .saturating_sub(QUIC_HANDSHAKE_BUDGET)
        .max(Duration::from_millis(2500));
    let (win, hit_from, hit_kind, nonce) =
        probe_for_hit(&mut socks, peer, ping_bytes, token, probe_budget).await?;
    drop(socks);

    let reply_to = if hit_from.port() != 0 {
        hit_from
    } else {
        peer
    };

    let server_cfg = tls::server_config(cert).ok()?;
    let runtime = quinn::default_runtime()?;
    let wrapped = super::socket::wrap_plain(Arc::clone(&win));
    let endpoint = Endpoint::new_with_abstract_socket(
        EndpointConfig::default(),
        Some(server_cfg),
        wrapped,
        runtime,
    )
    .ok()?;

    if hit_kind == PunchKind::Ping {
        let pong = PunchPacket::pong(token, nonce, reply_to);
        let (pong_buf, pong_len) = pong.encode();
        send_on_sock(&win, reply_to, &pong_buf[..pong_len]);
    }

    let ready1 = PunchPacket::ready(token, rand::random());
    let (r1_buf, r1_len) = ready1.encode();
    send_on_sock(&win, reply_to, &r1_buf[..r1_len]);
    tokio::time::sleep(READY_GAP).await;
    let ready2 = PunchPacket::ready(token, rand::random());
    let (r2_buf, r2_len) = ready2.encode();
    send_on_sock(&win, reply_to, &r2_buf[..r2_len]);

    accept_verified(&endpoint, ctrl_fp, QUIC_HANDSHAKE_BUDGET)
        .await
        .map(|(conn, first)| (conn, first, endpoint))
}

async fn accept_verified(
    endpoint: &Endpoint,
    ctrl_fp: [u8; 32],
    budget: Duration,
) -> Option<(Connection, RecvStream)> {
    tokio::time::timeout(budget, async {
        let mut opened = JoinSet::new();
        loop {
            tokio::select! {
                incoming = endpoint.accept() => {
                    let inc = incoming?;
                    if opened.len() >= 4 {
                        inc.refuse();
                        continue;
                    }
                    let Ok(connecting) = inc.accept() else {
                        continue;
                    };
                    opened.spawn(async move {
                        let Ok(conn) = connecting.await else {
                            return Err(());
                        };
                        if tls::peer_fingerprint(&conn) != Some(ctrl_fp) {
                            conn.close(0u32.into(), b"unauthorized");
                            return Err(());
                        }
                        match conn.accept_uni().await {
                            Ok(first) => Ok((conn, first)),
                            Err(_) => {
                                conn.close(0u32.into(), b"closed");
                                Err(())
                            }
                        }
                    });
                }
                Some(res) = opened.join_next(), if !opened.is_empty() => {
                    if let Ok(Ok((conn, first))) = res {
                        return Some((conn, first));
                    }
                }
            }
        }
    })
    .await
    .ok()
    .flatten()
}

async fn probe_for_hit(
    socks: &mut Vec<Arc<dyn AsyncUdpSocket>>,
    target: SocketAddr,
    pkt_bytes: &[u8],
    token: [u8; 16],
    budget: Duration,
) -> Option<(Arc<dyn AsyncUdpSocket>, SocketAddr, PunchKind, u64)> {
    let deadline = Instant::now() + budget;

    for chunk in socks.chunks(AUX_CHUNK) {
        for sock in chunk {
            send_on_sock(sock, target, pkt_bytes);
        }
        tokio::time::sleep(AUX_CHUNK_GAP).await;
    }

    let pass2_at = (Instant::now() + PASS2_DELAY).min(deadline);
    let pass1_wait = pass2_at.saturating_duration_since(Instant::now());
    if let Ok(Some((idx, from, kind, nonce))) =
        tokio::time::timeout(pass1_wait, wait_for_hit(socks, token)).await
    {
        let win = socks.swap_remove(idx);
        return Some((win, from, kind, nonce));
    }

    if Instant::now() < deadline {
        for chunk in socks.chunks(AUX_CHUNK) {
            for sock in chunk {
                send_on_sock(sock, target, pkt_bytes);
            }
            tokio::time::sleep(AUX_CHUNK_GAP).await;
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        if let Ok(Some((idx, from, kind, nonce))) =
            tokio::time::timeout(rem, wait_for_hit(socks, token)).await
        {
            let win = socks.swap_remove(idx);
            return Some((win, from, kind, nonce));
        }
    }

    None
}

async fn wait_for_hit(
    socks: &[Arc<dyn AsyncUdpSocket>],
    token: [u8; 16],
) -> Option<(usize, SocketAddr, PunchKind, u64)> {
    let mut dead = vec![false; socks.len()];
    poll_fn(|cx| {
        let mut any_alive = false;
        let mut hit_cap = false;
        let mut buf = [0u8; 512];
        for (idx, sock) in socks.iter().enumerate() {
            if dead[idx] {
                continue;
            }
            any_alive = true;
            let mut capped = true;
            for _ in 0..MAX_READS_PER_SOCKET_POLL {
                let mut bufs = [IoSliceMut::new(&mut buf)];
                let mut meta = [RecvMeta {
                    addr: SocketAddr::from(([0, 0, 0, 0], 0)),
                    len: 0,
                    stride: 0,
                    ecn: None,
                    dst_ip: None,
                }];
                match sock.as_ref().poll_recv(cx, &mut bufs, &mut meta) {
                    Poll::Ready(Ok(n)) if n > 0 => {
                        let len = meta[0].len.min(buf.len());
                        let pkt = &buf[..len];
                        if len >= PUNCH_MAGIC.len()
                            && pkt[..PUNCH_MAGIC.len()] == PUNCH_MAGIC
                            && let Some(parsed) = PunchPacket::decode(pkt)
                            && parsed.token == token
                            && matches!(parsed.kind, PunchKind::Pong | PunchKind::Ping)
                        {
                            return Poll::Ready(Some((
                                idx,
                                super::canonical(meta[0].addr),
                                parsed.kind,
                                parsed.nonce,
                            )));
                        }
                        if len == PROBE_LEN && pkt[..PROBE_MAGIC.len()] == PROBE_MAGIC {
                            continue;
                        }
                    }
                    Poll::Ready(Ok(_)) => {
                        capped = false;
                        break;
                    }
                    Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::WouldBlock => {
                        capped = false;
                        break;
                    }
                    Poll::Ready(Err(_)) => {
                        dead[idx] = true;
                        capped = false;
                        break;
                    }
                    Poll::Pending => {
                        capped = false;
                        break;
                    }
                }
            }
            if capped {
                hit_cap = true;
            }
        }
        if !any_alive {
            Poll::Ready(None)
        } else {
            if hit_cap {
                cx.waker().wake_by_ref();
            }
            Poll::Pending
        }
    })
    .await
}

fn bind_plain_aux(peer: SocketAddr) -> io::Result<std::net::UdpSocket> {
    crate::udp::bind_normal((Ipv6Addr::UNSPECIFIED, 0).into(), true).or_else(|_| {
        let any: SocketAddr = if peer.is_ipv6() {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        };
        crate::udp::bind_normal(any, false)
    })
}

fn bind_aux_sockets(punch: &Punch, peer: SocketAddr, count: usize) -> Vec<Arc<dyn AsyncUdpSocket>> {
    let mut socks = Vec::with_capacity(count);

    #[cfg(test)]
    if let Some(spawner) = punch.aux_spawner() {
        for _ in 0..count {
            match spawner.bind_aux() {
                Ok((sock, _)) => socks.push(sock),
                Err(e) => {
                    debug!(%e, bound = socks.len(), "test aux spawner stopped early");
                    break;
                }
            }
        }
        return socks;
    }

    let Some(runtime) = quinn::default_runtime() else {
        return socks;
    };

    let mut use_uplink = punch.uplink();

    for _ in 0..count {
        let std_sock = if let Some(uplink) = use_uplink {
            match crate::udp::bind_on_uplink_single(peer, uplink)
                .or_else(|_| crate::udp::bind_on_uplink(peer, uplink))
            {
                Ok(s) => Ok(s),
                Err(e) if socks.is_empty() => {
                    debug!(
                        %e,
                        iface = %uplink.iface_name,
                        "aux uplink socket bind unavailable, falling back to default bind"
                    );
                    use_uplink = None;
                    bind_plain_aux(peer)
                }
                Err(e) => Err(e),
            }
        } else {
            bind_plain_aux(peer)
        };
        match std_sock {
            Ok(s) => match runtime.wrap_udp_socket(s) {
                Ok(wrapped) => socks.push(wrapped),
                Err(e) => {
                    debug!(%e, bound = socks.len(), "aux socket wrap stopped early");
                    break;
                }
            },
            Err(e) => {
                debug!(%e, bound = socks.len(), "aux socket bind stopped early (EMFILE/limit)");
                break;
            }
        }
    }
    socks
}

fn send_on_sock(sock: &Arc<dyn AsyncUdpSocket>, to: SocketAddr, contents: &[u8]) {
    let dest = match (to, sock.local_addr()) {
        (SocketAddr::V4(v4), Ok(SocketAddr::V6(_))) => {
            SocketAddr::new(v4.ip().to_ipv6_mapped().into(), v4.port())
        }
        _ => to,
    };
    let _ = sock.try_send(&Transmit {
        destination: dest,
        ecn: None,
        contents,
        segment_size: None,
        src_ip: None,
    });
}
