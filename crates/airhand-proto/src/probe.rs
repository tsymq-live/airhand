use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

pub const PROBE_LEN: usize = 24;
pub const PROBE_MAGIC: [u8; 4] = *b"AHP1";
pub const FLAG_REQ: u8 = 0x01;
pub const FLAG_RESP: u8 = 0x02;

pub const REFLEX_LEN: usize = 32;
pub const REFLEX_MAGIC: [u8; 4] = [0x00, b'A', b'H', b'R'];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbePacket {
    pub flags: u8,
    pub nonce: u64,
    pub client_ts_us: u64,
}

impl ProbePacket {
    pub const fn request(nonce: u64, client_ts_us: u64) -> Self {
        Self {
            flags: FLAG_REQ,
            nonce,
            client_ts_us,
        }
    }

    pub fn encode(&self) -> [u8; PROBE_LEN] {
        let mut out = [0u8; PROBE_LEN];
        out[0..4].copy_from_slice(&PROBE_MAGIC);
        out[4] = self.flags;
        out[5..8].copy_from_slice(&[0, 0, 0]);
        out[8..16].copy_from_slice(&self.nonce.to_be_bytes());
        out[16..24].copy_from_slice(&self.client_ts_us.to_be_bytes());
        out
    }

    pub fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() != PROBE_LEN {
            return None;
        }
        if buf[0..4] != PROBE_MAGIC {
            return None;
        }
        let flags = buf[4];
        if flags != FLAG_REQ && flags != FLAG_RESP {
            return None;
        }
        if buf[5..8] != [0, 0, 0] {
            return None;
        }
        let nonce = u64::from_be_bytes(buf[8..16].try_into().ok()?);
        let client_ts_us = u64::from_be_bytes(buf[16..24].try_into().ok()?);
        Some(Self {
            flags,
            nonce,
            client_ts_us,
        })
    }

    pub fn make_response(req: &[u8]) -> Option<[u8; PROBE_LEN]> {
        let pkt = Self::decode(req)?;
        if pkt.flags != FLAG_REQ {
            return None;
        }
        let mut resp = [0u8; PROBE_LEN];
        resp.copy_from_slice(req);
        resp[4] = FLAG_RESP;
        Some(resp)
    }
}

pub struct ReflexPacket;

impl ReflexPacket {
    pub fn encode_request(nonce: u64) -> [u8; REFLEX_LEN] {
        let mut out = [0u8; REFLEX_LEN];
        out[0..4].copy_from_slice(&REFLEX_MAGIC);
        out[4] = FLAG_REQ;
        out[8..16].copy_from_slice(&nonce.to_be_bytes());
        out
    }

    pub fn decode_request(buf: &[u8]) -> Option<u64> {
        if buf.len() != REFLEX_LEN
            || buf[0..4] != REFLEX_MAGIC
            || buf[4] != FLAG_REQ
            || buf[5..8] != [0, 0, 0]
        {
            return None;
        }
        Some(u64::from_be_bytes(buf[8..16].try_into().ok()?))
    }

    pub fn encode_response(nonce: u64, observed: SocketAddr) -> [u8; REFLEX_LEN] {
        let mut out = [0u8; REFLEX_LEN];
        out[0..4].copy_from_slice(&REFLEX_MAGIC);
        out[4] = FLAG_RESP;
        out[6..8].copy_from_slice(&observed.port().to_be_bytes());
        out[8..16].copy_from_slice(&nonce.to_be_bytes());
        match observed.ip().to_canonical() {
            IpAddr::V4(v4) => {
                out[5] = 4;
                out[16..20].copy_from_slice(&v4.octets());
            }
            IpAddr::V6(v6) => {
                out[5] = 6;
                out[16..32].copy_from_slice(&v6.octets());
            }
        }
        out
    }

    pub fn decode_response(buf: &[u8]) -> Option<(u64, SocketAddr)> {
        if buf.len() != REFLEX_LEN || buf[0..4] != REFLEX_MAGIC || buf[4] != FLAG_RESP {
            return None;
        }
        let port = u16::from_be_bytes([buf[6], buf[7]]);
        if port == 0 {
            return None;
        }
        let nonce = u64::from_be_bytes(buf[8..16].try_into().ok()?);
        let ip = match buf[5] {
            4 => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(&buf[16..20]).ok()?)),
            6 => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(&buf[16..32]).ok()?)),
            _ => return None,
        };
        Some((nonce, SocketAddr::new(ip.to_canonical(), port)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_echo() {
        let req = ProbePacket::request(0x1122_3344_5566_7788, 9_876_543);
        let bytes = req.encode();
        assert_eq!(bytes.len(), PROBE_LEN);
        assert_eq!(ProbePacket::decode(&bytes), Some(req));

        let resp_bytes = ProbePacket::make_response(&bytes).unwrap();
        assert_eq!(resp_bytes.len(), PROBE_LEN);
        let resp = ProbePacket::decode(&resp_bytes).unwrap();
        assert_eq!(resp.flags, FLAG_RESP);
        assert_eq!(resp.nonce, req.nonce);
        assert_eq!(resp.client_ts_us, req.client_ts_us);

        assert!(ProbePacket::make_response(&resp_bytes).is_none());
    }

    #[test]
    fn rejects_invalid_length_magic_flags_and_reserved() {
        let req = ProbePacket::request(1, 2).encode();
        assert!(ProbePacket::decode(&req[..23]).is_none());

        let mut bad_magic = req;
        bad_magic[0] = b'X';
        assert!(ProbePacket::decode(&bad_magic).is_none());

        let mut bad_flags = req;
        bad_flags[4] = 0x09;
        assert!(ProbePacket::decode(&bad_flags).is_none());

        let mut bad_reserved = req;
        bad_reserved[6] = 1;
        assert!(ProbePacket::decode(&bad_reserved).is_none());
    }

    #[test]
    fn reflex_packet_roundtrips_v4_v6_and_canonical_mapped_addresses() {
        let req = ReflexPacket::encode_request(0xfeed_beef_cafe_babe);
        assert_eq!(req.len(), REFLEX_LEN);
        assert_eq!(
            ReflexPacket::decode_request(&req),
            Some(0xfeed_beef_cafe_babe)
        );
        assert!(ReflexPacket::decode_response(&req).is_none());

        let v4: SocketAddr = "203.0.113.42:54321".parse().unwrap();
        let resp4 = ReflexPacket::encode_response(0xfeed_beef_cafe_babe, v4);
        assert_eq!(
            ReflexPacket::decode_response(&resp4),
            Some((0xfeed_beef_cafe_babe, v4))
        );
        assert!(ReflexPacket::decode_request(&resp4).is_none());

        let mapped: SocketAddr = "[::ffff:198.51.100.7]:41000".parse().unwrap();
        let resp_mapped = ReflexPacket::encode_response(77, mapped);
        assert_eq!(
            ReflexPacket::decode_response(&resp_mapped),
            Some((77, "198.51.100.7:41000".parse().unwrap()))
        );

        let v6: SocketAddr = "[2001:db8::42]:51820".parse().unwrap();
        let resp6 = ReflexPacket::encode_response(99, v6);
        assert_eq!(ReflexPacket::decode_response(&resp6), Some((99, v6)));

        assert!(ReflexPacket::decode_request(&req[..31]).is_none());
        let mut bad_fam = resp4;
        bad_fam[5] = 9;
        assert!(ReflexPacket::decode_response(&bad_fam).is_none());
        let mut zero_port = resp4;
        zero_port[6] = 0;
        zero_port[7] = 0;
        assert!(ReflexPacket::decode_response(&zero_port).is_none());
    }
}
