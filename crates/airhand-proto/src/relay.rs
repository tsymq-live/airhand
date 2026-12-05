use minicbor::{Decode, Encode};

use crate::Role;

pub const TICKET_SIGN_DOMAIN: &[u8] = b"airhand-relay-ticket-v1\0";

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

#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub struct RelayTicket {
    #[cbor(n(0), with = "minicbor::bytes")]
    pub payload: Vec<u8>,
    #[cbor(n(1), with = "minicbor::bytes")]
    pub signature: [u8; 64],
}

#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub struct RelayAuth {
    #[cbor(n(0), with = "minicbor::bytes")]
    pub ticket: Vec<u8>,
}

#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub struct RelayReady {
    #[n(0)]
    pub ok: bool,
    #[n(1)]
    pub reason: Option<String>,
}
