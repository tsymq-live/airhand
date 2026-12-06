use std::net::{IpAddr, SocketAddr};

use minicbor::{Decode, Encode};
use serde::{Deserialize, Serialize};

use crate::cbor::open_enum;
use crate::{Role, SIGNAL_VERSION};

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RelayNodeSummary {
    #[n(0)]
    pub id: String,
    #[n(1)]
    pub name: String,
    #[n(2)]
    pub region: String,
    #[n(3)]
    pub addr: String,
    #[n(4)]
    pub cert_fp: String,
}

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NodeLatency {
    #[n(0)]
    pub node_id: String,
    #[n(1)]
    pub rtt_ms: u32,
}

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RelayAssignment {
    #[n(0)]
    pub node_id: String,
    #[n(1)]
    pub addr: String,
    #[n(2)]
    pub cert_fp: String,
    #[cbor(n(3), with = "minicbor::bytes")]
    pub ticket: Vec<u8>,
}

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccountInfo {
    #[n(0)]
    pub user_id: String,
    #[n(1)]
    pub username: String,
}

#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub struct ClientHello {
    #[n(0)]
    pub version: u16,
    #[n(1)]
    pub role: Role,
    #[n(2)]
    pub name: String,
    #[n(3)]
    pub os: String,
    #[n(4)]
    pub auth_token: Option<String>,
}

impl ClientHello {
    pub fn new(role: Role, name: String, os: String) -> Self {
        Self {
            version: SIGNAL_VERSION,
            role,
            name,
            os,
            auth_token: None,
        }
    }

    pub fn with_auth_token(mut self, token: Option<String>) -> Self {
        self.auth_token = token;
        self
    }
}

#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub struct ServerHello {
    #[n(0)]
    pub version: u16,
    #[n(1)]
    pub file_limit: Option<u64>,
    #[n(2)]
    pub api_url: Option<String>,
    #[n(3)]
    pub account: Option<AccountInfo>,
    #[cbor(n(4), skip_if = "Vec::is_empty")]
    pub relay_nodes: Vec<RelayNodeSummary>,
}

impl ServerHello {
    pub const fn new(file_limit: Option<u64>) -> Self {
        Self {
            version: SIGNAL_VERSION,
            file_limit,
            api_url: None,
            account: None,
            relay_nodes: Vec::new(),
        }
    }

    pub fn with_api_url(mut self, api_url: Option<String>) -> Self {
        self.api_url = api_url;
        self
    }

    pub fn with_account(mut self, account: Option<AccountInfo>) -> Self {
        self.account = account;
        self
    }

    pub fn with_relay_nodes(mut self, relay_nodes: Vec<RelayNodeSummary>) -> Self {
        self.relay_nodes = relay_nodes;
        self
    }
}

#[derive(Encode, Decode, Debug, Clone)]
pub enum ClientMsg {
    #[n(1)]
    Register {
        #[n(0)]
        reclaim: Option<Reclaim>,
        #[n(1)]
        keep: bool,
        #[n(2)]
        rekey: bool,
        #[cbor(n(3), with = "minicbor::bytes")]
        host_key: Option<[u8; 32]>,
    },
    #[n(2)]
    Connect {
        #[n(0)]
        req_id: u32,
        #[n(1)]
        code: u32,
        #[cbor(n(2), with = "minicbor::bytes")]
        resume: Option<ResumeToken>,
        #[cbor(n(3), with = "minicbor::bytes")]
        init: Vec<u8>,
        #[n(4)]
        preferred_node: Option<String>,
    },
    #[n(3)]
    Release,
    #[n(4)]
    Rekey {
        #[cbor(n(0), with = "minicbor::bytes")]
        secret: [u8; 16],
    },
    #[n(5)]
    Authenticate {
        #[n(0)]
        token: Option<String>,
    },
    #[n(6)]
    ReportLatency {
        #[n(0)]
        latencies: Vec<NodeLatency>,
    },
    #[n(7)]
    SessionDebugReport {
        #[n(0)]
        req_id: u32,
        #[n(1)]
        session_id: u64,
        #[n(2)]
        payload_json: String,
    },
}

pub type ResumeToken = [u8; 16];

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reclaim {
    #[n(0)]
    pub code: u32,
    #[cbor(n(1), with = "minicbor::bytes")]
    pub secret: [u8; 16],
}

#[derive(Encode, Decode, Debug, Clone)]
pub enum ServerMsg {
    #[n(1)]
    Registered {
        #[n(0)]
        code: u32,
        #[cbor(n(1), with = "minicbor::bytes")]
        secret: [u8; 16],
    },
    #[n(2)]
    ConnectResult {
        #[n(0)]
        req_id: u32,
        #[n(1)]
        grant: Option<SessionGrant>,
        #[n(2)]
        error: Option<ConnectError>,
    },
    #[n(3)]
    Incoming {
        #[n(0)]
        session_id: u64,
        #[n(1)]
        peer: Peer,
        #[n(2)]
        observed: SocketAddr,
        #[cbor(n(3), with = "minicbor::bytes")]
        init: Vec<u8>,
        #[n(4)]
        file_limit: Option<u64>,
        #[cbor(n(5), skip_if = "crate::session::is_false")]
        same_account: bool,
        #[cbor(n(6), skip_if = "Vec::is_empty")]
        relays: Vec<RelayAssignment>,
    },
    #[n(4)]
    HostOnline {
        #[n(0)]
        code: u32,
    },
    #[n(5)]
    Rekeyed {
        #[cbor(n(0), with = "minicbor::bytes")]
        secret: [u8; 16],
    },
    #[n(6)]
    AuthResult {
        #[n(0)]
        account: Option<AccountInfo>,
    },
    #[n(7)]
    DeviceStatus {
        #[n(0)]
        device_id: String,
        #[n(1)]
        code: u32,
        #[n(2)]
        online: bool,
        #[n(3)]
        name: String,
        #[n(4)]
        os: String,
    },
    #[n(8)]
    DeviceUnbound {
        #[n(0)]
        device_id: String,
    },
    #[n(9)]
    RelayNodes {
        #[n(0)]
        nodes: Vec<RelayNodeSummary>,
    },
    #[n(10)]
    SessionDebugRequest {
        #[n(0)]
        req_id: u32,
        #[n(1)]
        session_id: u64,
    },
}

impl ServerMsg {
    pub fn connect_result(req_id: u32, result: Result<SessionGrant, ConnectError>) -> Self {
        let (grant, error) = match result {
            Ok(g) => (Some(g), None),
            Err(e) => (None, Some(e)),
        };
        ServerMsg::ConnectResult {
            req_id,
            grant,
            error,
        }
    }
}

pub fn connect_outcome(
    grant: Option<SessionGrant>,
    error: Option<ConnectError>,
) -> Result<SessionGrant, ConnectError> {
    match (grant, error) {
        (Some(g), _) => Ok(g),
        (None, e) => Err(e.unwrap_or(ConnectError::Unknown(u32::MAX))),
    }
}

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    #[n(0)]
    pub name: String,
    #[n(1)]
    pub ip: IpAddr,
}

#[derive(Encode, Decode, Debug, Clone)]
pub struct SessionGrant {
    #[n(0)]
    pub session_id: u64,
    #[n(1)]
    pub host_name: String,
    #[n(2)]
    pub host_os: String,
    #[cbor(n(3), with = "minicbor::bytes")]
    pub resume: ResumeToken,
    #[n(4)]
    pub observed: SocketAddr,
    #[n(5)]
    pub file_limit: Option<u64>,
    #[cbor(n(6), skip_if = "crate::session::is_false")]
    pub guest_throttled: bool,
    #[cbor(n(7), skip_if = "Vec::is_empty")]
    pub relays: Vec<RelayAssignment>,
}

open_enum! {
    pub enum ConnectError {
        NotFound = 0 => "notFound",
        RateLimited = 1 => "rateLimited",
        Busy = 2 => "busy",
        Offline = 3 => "offline",
        Revoked = 4 => "revoked",
        GuestRelayDisabled = 5 => "guestRelayDisabled",
        NoRelayAvailable = 6 => "noRelayAvailable",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_connect_errors_keep_their_value() {
        #[derive(minicbor::Encode)]
        enum NewServerMsg {
            #[n(2)]
            ConnectResult {
                #[n(0)]
                req_id: u32,
                #[n(1)]
                grant: Option<u8>,
                #[n(2)]
                error: Option<NewError>,
            },
        }
        #[derive(minicbor::Encode)]
        #[cbor(index_only)]
        enum NewError {
            #[n(40)]
            Maintenance,
        }
        let wire = minicbor::to_vec(NewServerMsg::ConnectResult {
            req_id: 3,
            grant: None,
            error: Some(NewError::Maintenance),
        })
        .unwrap();
        let m: ServerMsg = minicbor::decode(&wire).unwrap();
        let ServerMsg::ConnectResult {
            req_id: 3,
            grant,
            error,
        } = m
        else {
            panic!("{m:?}")
        };
        assert_eq!(
            connect_outcome(grant, error).unwrap_err(),
            ConnectError::Unknown(40)
        );
    }
}
