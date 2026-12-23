//! Recovery is scoped to one offer. Never rebind a live signaling or media socket.
use super::{Punch, canonical, socket, tls};
use crate::net::DirectTransport;
use crate::paths::PathKind;
use quinn::{Endpoint, EndpointConfig};
use std::net::SocketAddr;
use tracing::{info, warn};

pub(super) const HIGH_COST_MS: f64 = 150.0;

// With only one reflector both NATs can remain unknown indefinitely.
// Race the physical mapping immediately when a system route could win first.
pub(super) fn early_birthday(
    primary: PathKind,
    alt: Option<PathKind>,
    local: super::nat::NatKind,
    remote: super::nat::NatKind,
) -> bool {
    use super::nat::NatKind;
    local == NatKind::Unknown
        && remote == NatKind::Unknown
        && alt.is_some_and(|other| {
            primary != other
                && (primary == PathKind::PhysicalBypass || other == PathKind::PhysicalBypass)
        })
}

pub(super) fn duplicate(a: PathKind, peer: SocketAddr, b: PathKind, other: SocketAddr) -> bool {
    a == b && canonical(peer) == canonical(other)
}

// Alternate full races with a fresh physical probe. A NAT may only admit
// traffic on the original mapping, so don't discard it permanently.
pub(super) fn refresh_due(round: u32, degraded: bool) -> bool {
    degraded && round >= 2 && round % 2 == 0
}

pub(super) async fn refresh(
    primary: &Punch,
    alt: Option<&DirectTransport>,
    cert: &tls::Cert,
    round: u32,
    role: &'static str,
) -> Option<DirectTransport> {
    // Windows may have enabled TUN after the initial signaling handshake.
    // Recheck only on scheduled recovery rounds, never on the media hot path.
    let old = primary.uplink().or_else(|| alt?.punch.uplink());
    if old.is_none() {
        match primary.retry_physical {
            socket::PhysicalRetry::Off => return None,
            socket::PhysicalRetry::DetectTun => {
                let env = crate::bypass::detect_tun_env().await;
                if !env.tun_detected {
                    return None;
                }
                let up = env.physical.as_ref()?;
                info!(round, role, interface = %up.iface_name, "TUN detected during direct recovery");
                return bind_fresh(up, cert, round, role, &env.status);
            }
            socket::PhysicalRetry::BindAgain => {}
        }
    }
    let (detected, status) = crate::bypass::detect_physical_uplink_fallback().await;
    let Some(up) = detected.as_ref().or(old) else {
        warn!(round, role, %status, "physical probe unavailable: no usable uplink");
        return None;
    };
    bind_fresh(up, cert, round, role, &status)
}

fn bind_fresh(
    up: &crate::bypass::PhysicalUplink,
    cert: &tls::Cert,
    round: u32,
    role: &'static str,
    status: &str,
) -> Option<DirectTransport> {
    for peer in [
        SocketAddr::from(([0; 4], 0)),
        SocketAddr::from(([0u16; 8], 0)),
    ] {
        let family = if peer.is_ipv4() { "IPv4" } else { "IPv6" };
        let result = (|| -> anyhow::Result<DirectTransport> {
            let (udp, punch, runtime) = socket::bind_bypass(peer, up)?;
            let endpoint = Endpoint::new_with_abstract_socket(
                EndpointConfig::default(),
                Some(tls::server_config(cert)?),
                udp,
                runtime,
            )?;
            Ok(DirectTransport {
                endpoint,
                punch,
                kind: PathKind::PhysicalBypass,
            })
        })();
        match result {
            Ok(tr) => {
                info!(round, role, %status, interface=%up.iface_name, local=?tr.endpoint.local_addr(), "fresh physical probe endpoint");
                return Some(tr);
            }
            Err(e) => warn!(round, role, family, %e, "physical probe bind failed"),
        }
    }
    None
}

// Bound log volume to one summary per family per round, including cancelled races.
#[derive(Default, Debug)]
struct Counts {
    attempts: usize,
    connected: usize,
    timed_out: usize,
    failed: usize,
    last_error: Option<String>,
}

pub(super) struct DialReport {
    round: u32,
    role: &'static str,
    families: [std::sync::Mutex<Counts>; 2],
}

impl DialReport {
    pub(super) fn new(round: u32, role: &'static str) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            round,
            role,
            families: Default::default(),
        })
    }

    pub(super) fn attempt(
        self: &std::sync::Arc<Self>,
        kind: PathKind,
        addr: SocketAddr,
    ) -> Option<Attempt> {
        if kind != PathKind::PhysicalBypass {
            return None;
        }
        let index = canonical(addr).is_ipv6() as usize;
        self.families[index].lock().unwrap().attempts += 1;
        Some(Attempt(self.clone(), index))
    }
}

pub(super) struct Attempt(std::sync::Arc<DialReport>, usize);

impl Attempt {
    pub(super) fn finish(self, result: Result<(), Option<String>>) {
        let mut counts = self.0.families[self.1].lock().unwrap();
        match result {
            Ok(()) => counts.connected += 1,
            Err(None) => counts.timed_out += 1,
            Err(Some(reason)) => {
                counts.failed += 1;
                counts.last_error = Some(reason);
            }
        }
    }
}

impl Drop for DialReport {
    fn drop(&mut self) {
        let [v4, v6] = &mut self.families;
        let stats = [v4.get_mut().unwrap(), v6.get_mut().unwrap()];
        if stats.iter().all(|s| s.attempts == 0) {
            return;
        }
        for (family, s) in ["IPv4", "IPv6"].into_iter().zip(stats) {
            info!(round=self.round, role=self.role, family, attempts=s.attempts,
                connected=s.connected, timeouts=s.timed_out, failed=s.failed,
                cancelled=s.attempts - s.connected - s.timed_out - s.failed,
                last_error=?s.last_error, "physical QUIC dial summary");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_round_requires_dual_transport_and_two_unknown_nats() {
        use super::super::nat::NatKind::{Cone, Unknown};
        use PathKind::{PhysicalBypass, System};
        assert!(early_birthday(System, Some(PhysicalBypass), Unknown, Unknown));
        assert!(early_birthday(PhysicalBypass, Some(System), Unknown, Unknown));
        assert!(!early_birthday(System, None, Unknown, Unknown));
        assert!(!early_birthday(PhysicalBypass, Some(PhysicalBypass), Unknown, Unknown));
        assert!(!early_birthday(PhysicalBypass, Some(System), Cone, Unknown));
        assert!(!early_birthday(System, Some(PhysicalBypass), Unknown, Cone));
    }

    #[test]
    fn refresh_is_bounded_and_alternates_with_full_races() {
        assert!(!refresh_due(2, false));
        assert!(!refresh_due(1, true));
        assert!(refresh_due(2, true));
        assert!(!refresh_due(39, true));
        assert!(refresh_due(40, true));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn independent_udp_mappings_survive_refresh() {
        use airhand_proto::probe::ReflexPacket;
        use std::time::Duration;
        use tokio::net::UdpSocket;
        let up = crate::bypass::PhysicalUplink {
            iface_name: "lo".into(),
            v4_if_index: Some(1),
            v4_ip: Some(std::net::Ipv4Addr::LOCALHOST),
            v6_if_index: None,
            v6_ip: None,
            dns_servers: vec![],
        };
        let check =
            socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None).unwrap();
        if check.bind_device(Some(b"lo")).is_err() {
            return;
        }
        let cert = tls::Cert::generate().unwrap();
        let old = bind_fresh(&up, &cert, 2, "test", "ready").unwrap();
        let new = bind_fresh(&up, &cert, 4, "test", "ready").unwrap();
        assert_ne!(
            old.endpoint.local_addr().unwrap().port(),
            new.endpoint.local_addr().unwrap().port()
        );
        let reflector = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = reflector.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let mut buf = [0; 256];
            loop {
                let (n, peer) = reflector.recv_from(&mut buf).await.unwrap();
                let nonce = ReflexPacket::decode_request(&buf[..n]).unwrap();
                reflector
                    .send_to(&ReflexPacket::encode_response(nonce, peer), peer)
                    .await
                    .unwrap();
            }
        });
        for tr in [&new, &old] {
            let observed = tr
                .punch
                .reflex_probe(target, Duration::from_secs(2))
                .await
                .unwrap();
            assert_eq!(observed.port(), tr.endpoint.local_addr().unwrap().port());
        }
        task.abort();
    }
}
