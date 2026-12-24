// Additional source-bound endpoints share neither route caches nor QUIC state.
// The normal endpoint remains available for existing mappings and reverse dials.
use super::*;

#[cfg(windows)]
pub(super) struct Race {
    pub(super) lanes: Vec<(Endpoint, Punch)>,
    pub(super) peers: Vec<SocketAddr>,
    tasks: Vec<OwnedTask<()>>,
}

fn targets(addrs: &[SocketAddr]) -> Vec<SocketAddr> {
    let mut seen = HashSet::new();
    let mut peers = Vec::new();
    for addr in addrs.iter().copied().map(canonical) {
        if addr.port() != 0 && is_global_unicast_ipv6(addr.ip()) && seen.insert(addr.ip()) {
            peers.push(addr);
            if peers.len() == 4 {
                break;
            }
        }
    }
    peers
}

#[cfg(windows)]
impl Race {
    pub(super) fn prepare(
        hub: &Arc<ControllerDirectHub>,
        primary: &Punch,
        alt: Option<&DirectTransport>,
        offer: &DirectOffer,
        ours: &mut Vec<SocketAddr>,
        token: [u8; 16],
    ) -> Self {
        let mut race = Self {
            lanes: vec![],
            peers: targets(&offer.addrs),
            tasks: vec![],
        };
        if race.peers.is_empty() {
            return race;
        }
        let Some(up) = primary.uplink().or_else(|| alt?.punch.uplink()) else {
            return race;
        };
        let mut seen = HashSet::new();
        for source in bypass::probe_sources(up, &bypass::collect_adapters()) {
            if race.lanes.len() == 4 || ours.len() >= airhand_proto::session::MAX_DIRECT_ADDRS {
                break;
            }
            let Some(ip) = source.v6_ip else {
                continue;
            };
            if !is_global_unicast_ipv6(ip.into()) || !seen.insert(ip) {
                continue;
            }
            let make = || -> Result<(Endpoint, Punch)> {
                let (udp, punch, runtime) = super::super::socket::bind_v6_source(&source)?;
                let ep = Endpoint::new_with_abstract_socket(
                    quinn::EndpointConfig::default(),
                    Some(tls::server_config(hub.cert())?),
                    udp,
                    runtime,
                )?;
                Ok((ep, punch))
            };
            let (ep, punch) = match make() {
                Ok(pair) => pair,
                Err(e) => {
                    warn!(%ip, %e, "IPv6 independent bind failed");
                    continue;
                }
            };
            let Ok(local) = ep.local_addr() else {
                continue;
            };
            let (mut rx, guard) = punch.register(token);
            let responder = punch.clone();
            race.tasks.push(OwnedTask(tokio::spawn(async move {
                let _guard = guard;
                while let Some(ev) = rx.recv().await {
                    if ev.pkt.kind == PunchKind::Ping && is_global_unicast_ipv6(ev.from.ip()) {
                        responder
                            .send_punch(ev.from, &PunchPacket::pong(token, ev.pkt.nonce, ev.from));
                    }
                }
            })));
            race.tasks.push(OwnedTask(tokio::spawn(
                hub.clone().accept_on(ep.clone(), PathKind::PhysicalBypass),
            )));
            info!(round=offer.round, %local, peers=?race.peers, "independent IPv6 direct candidates");
            ours.push(local);
            race.lanes.push((ep, punch));
        }
        race
    }
}

#[test]
fn unique_public_peers_before_alias_ports() {
    let addrs = [
        "[2001:2::6]:123",
        "[::1]:12",
        "[240e::1]:1",
        "[240e::1]:2",
        "[240e::2]:1",
        "[240e::3]:1",
        "[240e::4]:1",
        "[240e::5]:1",
    ]
    .map(|s| s.parse().unwrap());
    assert_eq!(targets(&addrs), [addrs[2], addrs[4], addrs[5], addrs[6]]);
}
