//! 边缘中继节点鉴权票据与控制流协议（ALPN `airhand-relay/1`）。

use minicbor::{Decode, Encode};

use crate::Role;

/// 签发和验证 Ed25519 RelayTicket 时使用的固定域分离前缀。
pub const TICKET_SIGN_DOMAIN: &[u8] = b"airhand-relay-ticket-v1\0";

/// 中心签发的短期中继会话票据明文负载（CBOR 编码，由 Ed25519 签名）。
#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub struct RelayTicketPayload {
    #[n(0)]
    pub session_id: u64,
    #[n(1)]
    pub node_id: String,
    #[n(2)]
    pub role: Role,
    #[n(3)]
    pub exp_unix: i64,
    #[n(4)]
    pub max_relay_kbps: Option<u64>,
    #[n(5)]
    pub file_limit: Option<u64>,
    #[cbor(n(6), skip_if = "crate::session::is_false")]
    pub guest_throttled: bool,
}

/// 已签名的无状态票据，边缘节点仅凭中心公钥即可本地验签。
#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub struct RelayTicket {
    #[cbor(n(0), with = "minicbor::bytes")]
    pub payload: Vec<u8>,
    #[cbor(n(1), with = "minicbor::bytes")]
    pub signature: [u8; 64],
}

/// 客户端连上边缘节点首条双向控制流发送的鉴权帧。
#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub struct RelayAuth {
    #[cbor(n(0), with = "minicbor::bytes")]
    pub ticket: Vec<u8>,
}

/// 边缘节点在验证票据并完成双端配对汇合（或失败拒连）后回发的控制帧。
#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub struct RelayReady {
    #[n(0)]
    pub ok: bool,
    #[n(1)]
    pub reason: Option<String>,
}
