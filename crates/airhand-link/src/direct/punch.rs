use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::ops::RangeInclusive;

use sha2::{Digest, Sha256};

pub const PUNCH_MAGIC: [u8; 4] = [0x00, b'A', b'H', b'P'];
pub const PING_LEN: usize = 32;
pub const PONG_LEN: usize = 48;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PunchKind {
    Ping = 1,
    Pong = 2,
    AuxPing = 3,
    Ready = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PunchPacket {
    pub kind: PunchKind,
    pub token: [u8; 16],
    pub nonce: u64,
    pub reflected: Option<SocketAddr>,
}

impl PunchPacket {
    pub const fn ping(token: [u8; 16], nonce: u64) -> Self {
        Self {
            kind: PunchKind::Ping,
            token,
            nonce,
            reflected: None,
        }
    }

    pub const fn aux_ping(token: [u8; 16], nonce: u64) -> Self {
        Self {
            kind: PunchKind::AuxPing,
            token,
            nonce,
            reflected: None,
        }
    }

    pub const fn ready(token: [u8; 16], nonce: u64) -> Self {
        Self {
            kind: PunchKind::Ready,
            token,
            nonce,
            reflected: None,
        }
    }

    pub fn pong(token: [u8; 16], nonce: u64, reflected: SocketAddr) -> Self {
        Self {
            kind: PunchKind::Pong,
            token,
            nonce,
            reflected: Some(super::canonical(reflected)),
        }
    }

    pub fn encode(&self) -> ([u8; PONG_LEN], usize) {
        let mut buf = [0u8; PONG_LEN];
        buf[0..4].copy_from_slice(&PUNCH_MAGIC);
        buf[4] = self.kind as u8;
        buf[8..24].copy_from_slice(&self.token);
        buf[24..32].copy_from_slice(&self.nonce.to_be_bytes());
        match self.kind {
            PunchKind::Ping | PunchKind::AuxPing | PunchKind::Ready => (buf, PING_LEN),
            PunchKind::Pong => {
                if let Some(addr) = self.reflected {
                    let addr = super::canonical(addr);
                    buf[6..8].copy_from_slice(&addr.port().to_be_bytes());
                    match addr.ip() {
                        IpAddr::V4(v4) => {
                            buf[5] = 4;
                            buf[32..36].copy_from_slice(&v4.octets());
                        }
                        IpAddr::V6(v6) => {
                            buf[5] = 6;
                            buf[32..48].copy_from_slice(&v6.octets());
                        }
                    }
                }
                (buf, PONG_LEN)
            }
        }
    }

    pub fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() < PING_LEN || buf[0..4] != PUNCH_MAGIC {
            return None;
        }
        let kind = match buf[4] {
            1 => PunchKind::Ping,
            2 => PunchKind::Pong,
            3 => PunchKind::AuxPing,
            4 => PunchKind::Ready,
            _ => return None,
        };
        let token: [u8; 16] = buf[8..24].try_into().ok()?;
        let nonce = u64::from_be_bytes(buf[24..32].try_into().ok()?);
        match kind {
            PunchKind::Ping | PunchKind::AuxPing | PunchKind::Ready => {
                if buf.len() != PING_LEN || buf[5..8] != [0, 0, 0] {
                    return None;
                }
                Some(Self {
                    kind,
                    token,
                    nonce,
                    reflected: None,
                })
            }
            PunchKind::Pong => {
                if buf.len() != PONG_LEN {
                    return None;
                }
                let reflected = match buf[5] {
                    0 => None,
                    4 => {
                        let port = u16::from_be_bytes([buf[6], buf[7]]);
                        if port == 0 {
                            return None;
                        }
                        let ip = IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(&buf[32..36]).ok()?));
                        Some(SocketAddr::new(ip.to_canonical(), port))
                    }
                    6 => {
                        let port = u16::from_be_bytes([buf[6], buf[7]]);
                        if port == 0 {
                            return None;
                        }
                        let ip =
                            IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(&buf[32..48]).ok()?));
                        Some(SocketAddr::new(ip.to_canonical(), port))
                    }
                    _ => return None,
                };
                Some(Self {
                    kind,
                    token,
                    nonce,
                    reflected,
                })
            }
        }
    }
}

pub fn derive_token(host_cert: &[u8; 32], ctrl_cert: &[u8; 32], round: u32) -> [u8; 16] {
    let mut h = Sha256::new();
    h.update(b"airhand-punch-v2");
    h.update(host_cert);
    h.update(ctrl_cert);
    h.update(round.to_be_bytes());
    let digest = h.finalize();
    digest[..16].try_into().unwrap()
}

fn wrap_port(candidate: i32) -> u16 {
    const MIN_PORT: i32 = 1024;
    const SPAN: i32 = 65535 - MIN_PORT + 1;
    ((candidate - MIN_PORT).rem_euclid(SPAN) + MIN_PORT) as u16
}

pub fn sequential_ports(base: u16, delta: Option<i32>) -> Vec<u16> {
    if base == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    seen.insert(base);

    let mut push = |p: i32| {
        let port = wrap_port(p);
        if seen.insert(port) {
            out.push(port);
        }
    };

    if let Some(d) = delta
        && (1..=32).contains(&d.abs())
    {
        for k in 1..=16 {
            push(base as i32 + k * d);
        }
        for offset in [1, -1, 2, -2, 3, -3, 4, -4, 5, 6, 7, 8] {
            push(base as i32 + offset);
        }
    } else {
        for offset in [
            1, -1, 2, -2, 3, -3, 4, -4, 5, 6, 7, 8, 9, 10, 11, 12,
        ] {
            push(base as i32 + offset);
        }
    }
    out
}

pub fn birthday_ports(
    count: usize,
    avoid: &HashSet<u16>,
    range: Option<RangeInclusive<u16>>,
) -> Vec<u16> {
    birthday_ports_for_peer(count, avoid, range, &[])
}

pub fn birthday_ports_for_peer(
    count: usize,
    avoid: &HashSet<u16>,
    range: Option<RangeInclusive<u16>>,
    peer_hint_ports: &[u16],
) -> Vec<u16> {
    if count == 0 {
        return Vec::new();
    }
    if let Some(r) = range {
        let lo = (*r.start()).max(1);
        let hi = *r.end();
        if lo > hi {
            return Vec::new();
        }
        let mut pool: Vec<u16> = (lo..=hi).filter(|p| !avoid.contains(p)).collect();
        let take = count.min(pool.len());
        for i in 0..take {
            let j = rand::random_range(i..pool.len());
            pool.swap(i, j);
        }
        pool.truncate(take);
        return pool;
    }

    let mut out = Vec::with_capacity(count);
    let mut seen = avoid.clone();
    let hints: Vec<u16> = peer_hint_ports.iter().copied().filter(|&p| p >= 1024).collect();
    if let Some(&first_hint) = hints.first() {
        let seed_cap = (count / 8).min(24).min(count);
        for p in sequential_ports(first_hint, None) {
            if out.len() >= seed_cap {
                break;
            }
            if seen.insert(p) {
                out.push(p);
            }
        }
    }

    // Two distinct nearby public mappings suggest a bounded NAT allocation
    // pool. Spend part of the existing budget there, keeping broad coverage.
    if let (Some(&lo), Some(&hi)) = (hints.iter().min(), hints.iter().max())
        && lo != hi && hi - lo <= 4096
    {
        let mid = lo + (hi - lo) / 2;
        sample_band(mid.saturating_sub(3072).max(1024), mid.saturating_add(3072),
                    count / 2, &mut out, &mut seen);
    }

    let low_hints = hints.iter().filter(|&&p| p <= 32767).count();
    let high_hints = hints.iter().filter(|&&p| p >= 32768).count();
    let rem = count.saturating_sub(out.len());

    if low_hints > 0 && high_hints == 0 {
        let low_target = out.len() + (rem * 3) / 4;
        sample_band(1024, 32767, low_target, &mut out, &mut seen);
        sample_band(32768, 65535, count, &mut out, &mut seen);
        if out.len() < count {
            sample_band(1024, 32767, count, &mut out, &mut seen);
        }
    } else if low_hints > 0 && high_hints > 0 {
        let low_target = out.len() + rem / 2;
        sample_band(1024, 32767, low_target, &mut out, &mut seen);
        sample_band(32768, 65535, count, &mut out, &mut seen);
        if out.len() < count {
            sample_band(1024, 32767, count, &mut out, &mut seen);
        }
    } else {
        let high_target = out.len() + (rem * 3) / 4;
        sample_band(32768, 65535, high_target, &mut out, &mut seen);
        sample_band(1024, 32767, count, &mut out, &mut seen);
        if out.len() < count {
            sample_band(32768, 65535, count, &mut out, &mut seen);
        }
    }
    out
}

fn sample_band(
    lo: u16,
    hi: u16,
    target_total: usize,
    out: &mut Vec<u16>,
    seen: &mut HashSet<u16>,
) {
    let max_attempts = (target_total.saturating_sub(out.len())) * 8 + 32;
    for _ in 0..max_attempts {
        if out.len() >= target_total {
            break;
        }
        let p = rand::random_range(lo..=hi);
        if seen.insert(p) {
            out.push(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punch_packets_roundtrip_and_reject_malformed() {
        let tok = [0x42; 16];
        for (pkt, expected_len) in [
            (PunchPacket::ping(tok, 1), PING_LEN),
            (PunchPacket::aux_ping(tok, 2), PING_LEN),
            (PunchPacket::ready(tok, 3), PING_LEN),
            (
                PunchPacket::pong(tok, 4, "203.0.113.5:5000".parse().unwrap()),
                PONG_LEN,
            ),
            (
                PunchPacket::pong(tok, 5, "[2001:db8::1]:6000".parse().unwrap()),
                PONG_LEN,
            ),
        ] {
            let (buf, len) = pkt.encode();
            assert_eq!(len, expected_len);
            assert_eq!(PunchPacket::decode(&buf[..len]), Some(pkt));
        }

        let mapped_pong = PunchPacket::pong(tok, 9, "[::ffff:192.0.2.9]:7777".parse().unwrap());
        let (buf, len) = mapped_pong.encode();
        let decoded = PunchPacket::decode(&buf[..len]).unwrap();
        assert_eq!(decoded.reflected, Some("192.0.2.9:7777".parse().unwrap()));

        let (mut bad, len) = PunchPacket::ping(tok, 1).encode();
        bad[0] = b'x';
        assert!(PunchPacket::decode(&bad[..len]).is_none());

        let (mut bad_len, _) = PunchPacket::ping(tok, 1).encode();
        assert!(PunchPacket::decode(&bad_len[..PING_LEN - 1]).is_none());
        bad_len[5] = 1;
        assert!(PunchPacket::decode(&bad_len[..PING_LEN]).is_none());

        let (mut zero_port_pong, plen) =
            PunchPacket::pong(tok, 4, "203.0.113.5:5000".parse().unwrap()).encode();
        zero_port_pong[6] = 0;
        zero_port_pong[7] = 0;
        assert!(PunchPacket::decode(&zero_port_pong[..plen]).is_none());
    }

    #[test]
    fn derive_token_is_deterministic_and_round_scoped() {
        let h = [0x11; 32];
        let c = [0x22; 32];
        let t1 = derive_token(&h, &c, 1);
        let t1b = derive_token(&h, &c, 1);
        let t2 = derive_token(&h, &c, 2);
        let t_swapped = derive_token(&c, &h, 1);
        assert_eq!(t1, t1b);
        assert_ne!(t1, t2);
        assert_ne!(t1, t_swapped);
    }

    #[test]
    fn sequential_ports_prioritize_stride_and_wrap_safely() {
        let ports = sequential_ports(40000, Some(3));
        assert_eq!(&ports[..4], &[40003, 40006, 40009, 40012]);
        assert!(!ports.contains(&40000));

        let neg = sequential_ports(40000, Some(-2));
        assert_eq!(&neg[..3], &[39998, 39996, 39994]);

        let wrapped = sequential_ports(65534, Some(4));
        assert_eq!(wrapped[0], 1026);
        assert!(wrapped.iter().all(|&p| p >= 1024));

        let generic = sequential_ports(50000, None);
        assert!(generic.contains(&50001));
        assert!(generic.contains(&49999));
        assert!(!generic.contains(&50000));
    }

    #[test]
    fn birthday_ports_are_distinct_avoid_excluded_and_bias_ephemeral_range() {
        let avoid: HashSet<u16> = [40000, 40001, 40002].into_iter().collect();
        let ranged = birthday_ports(64, &avoid, Some(40000..=40200));
        assert_eq!(ranged.len(), 64);
        let unique: HashSet<u16> = ranged.iter().copied().collect();
        assert_eq!(unique.len(), 64);
        assert!(unique.is_disjoint(&avoid));
        assert!(unique.iter().all(|&p| (40000..=40200).contains(&p)));

        let prod = birthday_ports(256, &avoid, None);
        assert_eq!(prod.len(), 256);
        let high_count = prod.iter().filter(|&&p| p >= 32768).count();
        assert!(high_count >= 160, "high_count={high_count}");

        let high_hinted = birthday_ports_for_peer(256, &avoid, None, &[50635]);
        assert_eq!(high_hinted.len(), 256);
        let high_hint_count = high_hinted.iter().filter(|&&p| p >= 32768).count();
        assert!(high_hint_count >= 160, "high_hint_count={high_hint_count}");
    }

    #[test]
    fn birthday_ports_for_peer_adapts_to_low_band_hints_and_seeds_offsets() {
        let avoid: HashSet<u16> = [11858, 11859, 21305].into_iter().collect();
        let low_hinted = birthday_ports_for_peer(256, &avoid, None, &[11858, 10497]);
        assert_eq!(low_hinted.len(), 256);
        let unique: HashSet<u16> = low_hinted.iter().copied().collect();
        assert_eq!(unique.len(), 256);
        assert!(unique.is_disjoint(&avoid));

        let low_count = low_hinted.iter().filter(|&&p| p <= 32767).count();
        assert!(low_count >= 160, "low_count={low_count}");
        assert!(unique.iter().filter(|&&p| (8105..=14249).contains(&p)).count() >= 128);
        assert!(unique.contains(&11857));
        assert!(unique.contains(&11860));
        assert!(unique.contains(&11861));
    }
}
