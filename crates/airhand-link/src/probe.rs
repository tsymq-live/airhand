use std::collections::HashMap;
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

async fn probe_single(
    node: RelayNodeSummary,
    uplink: Option<PhysicalUplink>,
) -> Option<NodeLatency> {
    let addr = node.addr.trim();
    if addr.is_empty() {
        return None;
    }
    let resolved = if let Some(up) = &uplink {
        bypass::resolve_via_uplink(addr, up).await.ok()?
    } else {
        timeout(RESOLVE_TIMEOUT, tokio::net::lookup_host(addr))
            .await
            .ok()?
            .ok()?
            .collect()
    };
    // UDP connect does not verify reachability. Probe both families concurrently,
    // bounded to one usable address per family per transport.
    let mut families = [false; 2];
    let mut tasks = JoinSet::new();
    for raw in resolved {
        let target = SocketAddr::new(raw.ip().to_canonical(), raw.port());
        let used = &mut families[target.is_ipv6() as usize];
        if *used || !usable_probe_addr(target) {
            continue;
        }
        let sock = if let Some(up) = &uplink {
            if bypass::is_fake_or_tun_ip(target.ip())
                || (target.is_ipv4() && up.v4_if_index.is_none())
                || (target.is_ipv6() && up.v6_if_index.is_none())
            {
                continue;
            }
            let Ok(raw) = crate::udp::bind_on_uplink_single(target, up) else {
                continue;
            };
            if raw.set_nonblocking(true).is_err() {
                continue;
            }
            let Ok(sock) = UdpSocket::from_std(raw) else {
                continue;
            };
            sock
        } else {
            let bind: SocketAddr = if target.is_ipv6() {
                (Ipv6Addr::UNSPECIFIED, 0).into()
            } else {
                (Ipv4Addr::UNSPECIFIED, 0).into()
            };
            let Ok(sock) = UdpSocket::bind(bind).await else {
                continue;
            };
            sock
        };
        if sock.connect(target).await.is_ok() {
            *used = true;
            tasks.spawn(measure_socket(node.id.clone(), sock));
        }
    }
    let mut best: Option<NodeLatency> = None;
    while let Some(result) = tasks.join_next().await {
        if let Ok(Some(lat)) = result
            && best
                .as_ref()
                .is_none_or(|old| lat.route_cost_ms() < old.route_cost_ms())
        {
            best = Some(lat);
        }
    }
    best
}

async fn measure_socket(node_id: String, sock: UdpSocket) -> Option<NodeLatency> {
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
        node_id,
        rtt_ms: median,
        loss_pct: Some(((PROBE_SAMPLES - samples.len()) * 100 / PROBE_SAMPLES) as u8),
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
    let mut best: HashMap<String, NodeLatency> = HashMap::new();
    while let Some(res) = set.join_next().await {
        if let Ok(Some(lat)) = res {
            let old = best
                .entry(lat.node_id.clone())
                .or_insert_with(|| lat.clone());
            if lat.route_cost_ms() < old.route_cost_ms() {
                *old = lat;
            }
        }
    }
    let mut sorted: Vec<_> = best.into_values().collect();
    sorted.sort_by(|a, b| {
        a.route_cost_ms()
            .cmp(&b.route_cost_ms())
            .then_with(|| a.node_id.cmp(&b.node_id))
    });
    sorted.truncate(MAX_REPORTED_LATENCIES);
    sorted
}

pub(crate) async fn resolve_reflectors(
    base: &[SocketAddr],
    nodes: &[RelayNodeSummary],
) -> Vec<SocketAddr> {
    resolve_reflectors_with_uplink(base, nodes, None).await
}

// Keep one address per family for each relay, even when DNS returns A first.
fn reflector_pair(addrs: impl IntoIterator<Item = SocketAddr>) -> [Option<SocketAddr>; 2] {
    let mut pair = [None, None];
    for raw in addrs {
        let addr = SocketAddr::new(raw.ip().to_canonical(), raw.port());
        if usable_probe_addr(addr) && !bypass::is_fake_or_tun_ip(addr.ip()) && !addr.ip().is_loopback() {
            pair[addr.is_ipv6() as usize].get_or_insert(addr);
        }
    }
    pair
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
            && !bypass::is_fake_or_tun_ip(addr.ip())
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
                let addresses = bypass::resolve_via_uplink(&addr_str, u).await.ok()?;
                Some(reflector_pair(addresses))
            } else {
                let addresses = timeout(
                    Duration::from_millis(1500),
                    tokio::net::lookup_host(addr_str),
                ).await.ok()?.ok()?;
                Some(reflector_pair(addresses))
            }
        });
    }
    while let Some(res) = set.join_next().await {
        if let Ok(Some(pair)) = res {
            for addr in pair.into_iter().flatten() {
                if !out.contains(&addr) {
                    out.push(addr);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_stack_reflectors_ignore_synthetic_answers_in_either_order() {
        let v4 = "192.0.2.4:4433".parse().unwrap();
        let v6 = "[240e::10]:4433".parse().unwrap();
        let fake = "[2001:2::6]:4433".parse().unwrap();
        for addresses in [[fake, v4, v6], [v6, fake, v4]] {
            assert_eq!(reflector_pair(addresses), [Some(v4), Some(v6)]);
        }
    }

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
