//! 固定 24 字节轻量级 UDP RTT 探测报文格式（与 QUIC 复用同一 UDP 4433 端口，1:1 回包防放大）。
//!
//! 线格式：
//! - `[0..4]`  魔数 ASCII `"AHP1"`
//! - `[4]`     标志：`0x01` = 请求，`0x02` = 响应
//! - `[5..8]`  保留字节（必须全为 `0`）
//! - `[8..16]` `nonce: u64`（大端序）
//! - `[16..24]` `client_ts_us: u64`（大端序）

pub const PROBE_LEN: usize = 24;
pub const PROBE_MAGIC: [u8; 4] = *b"AHP1";
pub const FLAG_REQ: u8 = 0x01;
pub const FLAG_RESP: u8 = 0x02;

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

    /// 严格 1:1 构造成本最低的探测响应包，仅当输入为合法请求时返回 `Some(24B)`。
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

        // Response packet must not trigger another response (no ping-pong loop).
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
}
