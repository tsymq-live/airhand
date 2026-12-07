use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::{Duration, Instant};

use airhand_proto::probe::{FLAG_RESP, PROBE_LEN, ProbePacket};
use airhand_proto::signal::{NodeLatency, RelayNodeSummary};
use tokio::net::UdpSocket;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

use crate::bypass::{self, PhysicalUplink};

pub const MAX_REPORTED_LATENCIES: usize = 8;

const PROBE_SAMPLES: usize = 3;
const PROBE_INTERVAL: Duration = Duration::from_millis(100);
const SAMPLE_TIMEOUT: Duration = Duration::from_millis(500);
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_PROBE_NODES: usize = 32;

fn usable_probe_addr(addr: SocketAddr) -> bool {
    if addr.port() == 0 {
        return false;
    }
    match addr.ip() {
        IpAddr::V4(v4) => !(v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast()),
        IpAddr::V6(v6) => !(v6.is_unspecified() || v6.is_multicast()),
    }
}

async fn bind_and_connect(addrs: impl IntoIterator<Item = SocketAddr>) -> Option<UdpSocket> {
    for raw in addrs {
        let target = SocketAddr::new(raw.ip().to_canonical(), raw.port());
        if !usable_probe_addr(target) {
            continue;
        }
        let bind_addr: SocketAddr = if target.is_ipv6() {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        };
        let Ok(sock) = UdpSocket::bind(bind_addr).await else {
            continue;
        };
        if sock.connect(target).await.is_ok() {
            return Some(sock);
        }
    }
    None
}

async fn probe_single(
    node: RelayNodeSummary,
    uplink: Option<PhysicalUplink>,
) -> Option<NodeLatency> {
    let addr_str = node.addr.trim();
    if addr_str.is_empty() {
        return None;
    }
    let sock = if let Some(ref up) = uplink {
        let resolved = bypass::resolve_via_uplink(addr_str, up).await.ok()?;
        let mut connected = None;
        for raw in resolved {
            let target = SocketAddr::new(raw.ip().to_canonical(), raw.port());
            if !usable_probe_addr(target) {
                continue;
            }
            if !((target.is_ipv4() && up.v4_if_index.is_some())
                || (target.is_ipv6() && up.v6_if_index.is_some()))
            {
                continue;
            }
            let Ok(std_sock) = crate::udp::bind_on_uplink_single(target, up) else {
                continue;
            };
            if std_sock.set_nonblocking(true).is_err() {
                continue;
            }
            let Ok(sock) = UdpSocket::from_std(std_sock) else {
                continue;
            };
            if sock.connect(target).await.is_ok() {
                connected = Some(sock);
                break;
            }
        }
        connected?
    } else {
        let resolved = timeout(RESOLVE_TIMEOUT, tokio::net::lookup_host(addr_str))
            .await
            .ok()?
            .ok()?;
        bind_and_connect(resolved).await?
    };

    let mut samples: Vec<u32> = Vec::with_capacity(PROBE_SAMPLES);
    let mut buf = [0u8; 64];
    for idx in 0..PROBE_SAMPLES {
        if idx > 0 {
            sleep(PROBE_INTERVAL).await;
        }
        let nonce: u64 = rand::random();
        let req = ProbePacket::request(nonce, crate::clock::now_us()).encode();
        let started = Instant::now();
        if sock.send(&req).await.is_err() {
            continue;
        }
        let deadline = tokio::time::Instant::now() + SAMPLE_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match timeout(remaining, sock.recv(&mut buf)).await {
                Ok(Ok(n)) if n == PROBE_LEN => {
                    if let Some(pkt) = ProbePacket::decode(&buf[..n])
                        && pkt.flags == FLAG_RESP
                        && pkt.nonce == nonce
                    {
                        let rtt = started.elapsed().as_millis().clamp(1, 60_000) as u32;
                        samples.push(rtt);
                        break;
                    }
                }
                Ok(Ok(_)) => continue,
                _ => break,
            }
        }
    }

    if samples.is_empty() {
        return None;
    }
    samples.sort_unstable();
    let median = samples[samples.len() / 2];
    Some(NodeLatency {
        node_id: node.id,
        rtt_ms: median,
    })
}

pub async fn probe_nodes(nodes: &[RelayNodeSummary]) -> Vec<NodeLatency> {
    probe_nodes_with_uplink(nodes, None).await
}

pub async fn probe_nodes_with_uplink(
    nodes: &[RelayNodeSummary],
    uplink: Option<&PhysicalUplink>,
) -> Vec<NodeLatency> {
    if nodes.is_empty() {
        return Vec::new();
    }
    let mut set = JoinSet::new();
    for node in nodes.iter().take(MAX_PROBE_NODES).cloned() {
        if let Some(up) = uplink {
            let n2 = node.clone();
            let u2 = up.clone();
            set.spawn(probe_single(n2, Some(u2)));
        }
        set.spawn(probe_single(node, None));
    }
    let mut best: HashMap<String, u32> = HashMap::new();
    while let Some(res) = set.join_next().await {
        if let Ok(Some(lat)) = res {
            best.entry(lat.node_id)
                .and_modify(|cur| *cur = (*cur).min(lat.rtt_ms))
                .or_insert(lat.rtt_ms);
        }
    }
    let mut heap = BinaryHeap::with_capacity(best.len());
    for (node_id, rtt_ms) in best {
        heap.push((Reverse(rtt_ms), Reverse(node_id), rtt_ms));
    }
    let mut sorted = Vec::with_capacity(heap.len().min(MAX_REPORTED_LATENCIES));
    while let Some((_, Reverse(node_id), rtt_ms)) = heap.pop() {
        sorted.push(NodeLatency { node_id, rtt_ms });
        if sorted.len() >= MAX_REPORTED_LATENCIES {
            break;
        }
    }
    sorted
}

pub(crate) async fn resolve_reflectors(
    base: &[SocketAddr],
    nodes: &[RelayNodeSummary],
) -> Vec<SocketAddr> {
    resolve_reflectors_with_uplink(base, nodes, None).await
}

pub(crate) async fn resolve_reflectors_with_uplink(
    base: &[SocketAddr],
    nodes: &[RelayNodeSummary],
    uplink: Option<&PhysicalUplink>,
) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    for &raw in base {
        let addr = SocketAddr::new(raw.ip().to_canonical(), raw.port());
        if usable_probe_addr(addr)
            && (uplink.is_none() || !bypass::is_fake_or_tun_ip(addr.ip()))
            && !out.contains(&addr)
        {
            out.push(addr);
        }
    }
    let mut set = JoinSet::new();
    for node in nodes.iter().take(6) {
        let addr_str = node.addr.trim().to_owned();
        if addr_str.is_empty() {
            continue;
        }
        let up = uplink.cloned();
        set.spawn(async move {
            if let Some(ref u) = up {
                bypass::resolve_via_uplink(&addr_str, u)
                    .await
                    .ok()?
                    .into_iter()
                    .map(|raw| SocketAddr::new(raw.ip().to_canonical(), raw.port()))
                    .find(|&addr| usable_probe_addr(addr) && !bypass::is_fake_or_tun_ip(addr.ip()))
            } else {
                let iter = timeout(
                    Duration::from_millis(1500),
                    tokio::net::lookup_host(addr_str),
                )
                .await
                .ok()?
                .ok()?;
                iter.map(|raw| SocketAddr::new(raw.ip().to_canonical(), raw.port()))
                    .find(|&addr| usable_probe_addr(addr))
            }
        });
    }
    while let Some(res) = set.join_next().await {
        if let Ok(Some(addr)) = res
            && !out.contains(&addr)
        {
            out.push(addr);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn spawn_echo_server(delay: Duration) -> (String, tokio::task::JoinHandle<()>) {
        let sock = UdpSocket::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let addr = sock.local_addr().unwrap().to_string();
        let h = tokio::spawn(async move {
            let mut buf = [0u8; 64];
            while let Ok((n, from)) = sock.recv_from(&mut buf).await {
                if let Some(resp) = ProbePacket::make_response(&buf[..n]) {
                    if !delay.is_zero() {
                        sleep(delay).await;
                    }
                    let _ = sock.send_to(&resp, from).await;
                }
            }
        });
        (addr, h)
    }

    #[tokio::test]
    async fn probes_median_rtt_and_sorts_fastest_first() {
        let (fast_addr, fast_task) = spawn_echo_server(Duration::from_millis(2)).await;
        let (slow_addr, slow_task) = spawn_echo_server(Duration::from_millis(45)).await;
        let nodes = vec![
            RelayNodeSummary {
                id: "node-slow".into(),
                name: "Slow".into(),
                region: "us".into(),
                addr: slow_addr,
                cert_fp: String::new(),
            },
            RelayNodeSummary {
                id: "node-fast".into(),
                name: "Fast".into(),
                region: "hk".into(),
                addr: fast_addr,
                cert_fp: String::new(),
            },
            RelayNodeSummary {
                id: "node-empty".into(),
                name: "Empty".into(),
                region: "eu".into(),
                addr: String::new(),
                cert_fp: String::new(),
            },
        ];

        let results = probe_nodes(&nodes).await;
        fast_task.abort();
        slow_task.abort();

        assert_eq!(results.len(), 2);
        assert_eq!(results[0].node_id, "node-fast");
        assert_eq!(results[1].node_id, "node-slow");
        assert!(results[0].rtt_ms < results[1].rtt_ms);
        assert!(results[1].rtt_ms >= 35);
    }
}
