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
    /// Missing in older reports. Probe timeouts, not media packet loss.
    #[n(2)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loss_pct: Option<u8>,
}

impl NodeLatency {
    /// Keep measured RTT intact for diagnostics. A small burst of three probes
    /// provides coarse loss evidence, so cap the extra cost at 300 ms.
    pub fn route_cost_ms(&self) -> u32 {
        self.rtt_ms.saturating_add(u32::from(self.loss_pct.unwrap_or(0).min(100)) * 3)
    }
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

#[derive(Encode, Decode, Clone, PartialEq, Eq)]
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

impl std::fmt::Debug for ClientHello {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientHello")
            .field("version", &self.version)
            .field("role", &self.role)
            .field("name", &self.name)
            .field("os", &self.os)
            .field(
                "auth_token",
                &self.auth_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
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
    #[n(4)]
    pub relay_nodes: Vec<RelayNodeSummary>,
    #[n(5)]
    pub wake_lan: Option<bool>,
}

impl ServerHello {
    pub const fn new(file_limit: Option<u64>) -> Self {
        Self {
            version: SIGNAL_VERSION,
            file_limit,
            api_url: None,
            account: None,
            relay_nodes: Vec::new(),
            wake_lan: None,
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

/// Only devices with a confirmed magic-packet setting advertise a target MAC.
/// Other adapters can still relay on their local broadcast domain.
#[derive(Encode, Decode, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct WakeNetwork {
    #[n(0)]
    pub lan: [u8; 32],
    #[n(1)]
    pub mac: Option<[u8; 6]>,
}

impl WakeNetwork {
    pub fn valid(&self) -> bool {
        self.lan != [0; 32] && self.mac.is_none_or(|m| m != [0; 6] && m[0] & 1 == 0)
    }
}

#[derive(Encode, Decode, Clone)]
pub enum ClientMsg {
    #[n(7)]
    WakeReport {
        #[n(0)]
        networks: Vec<WakeNetwork>,
    },
    #[n(8)]
    WakeResult {
        #[n(0)]
        request: u64,
        #[n(1)]
        sent: bool,
    },
    #[n(0)]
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
    #[n(1)]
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
    #[n(2)]
    Release,
    #[n(3)]
    Rekey {
        #[cbor(n(0), with = "minicbor::bytes")]
        secret: [u8; 16],
    },
    #[n(4)]
    Authenticate {
        #[n(0)]
        token: Option<String>,
    },
    #[n(5)]
    ReportLatency {
        #[n(0)]
        latencies: Vec<NodeLatency>,
    },
    #[n(6)]
    SessionDebugReport {
        #[n(0)]
        req_id: u32,
        #[n(1)]
        session_id: u64,
        #[n(2)]
        payload_json: String,
    },
}

impl std::fmt::Debug for ClientMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WakeReport { .. } => f.write_str("WakeReport"),
            Self::WakeResult { sent, .. } => f.debug_tuple("WakeResult").field(sent).finish(),
            Self::Register {
                reclaim,
                keep,
                rekey,
                host_key,
            } => f
                .debug_struct("Register")
                .field("reclaim", reclaim)
                .field("keep", keep)
                .field("rekey", rekey)
                .field("has_host_key", &host_key.is_some())
                .finish(),
            Self::Connect {
                req_id,
                code,
                resume,
                init,
                preferred_node,
            } => f
                .debug_struct("Connect")
                .field("req_id", req_id)
                .field("code", code)
                .field("resume", &resume.as_ref().map(|_| "[REDACTED]"))
                .field("init_len", &init.len())
                .field("preferred_node", preferred_node)
                .finish(),
            Self::Release => f.write_str("Release"),
            Self::Rekey { .. } => f
                .debug_struct("Rekey")
                .field("secret", &"[REDACTED]")
                .finish(),
            Self::Authenticate { token } => f
                .debug_struct("Authenticate")
                .field("token", &token.as_ref().map(|_| "[REDACTED]"))
                .finish(),
            Self::ReportLatency { latencies } => f
                .debug_struct("ReportLatency")
                .field("latencies", latencies)
                .finish(),
            Self::SessionDebugReport {
                req_id,
                session_id,
                payload_json,
            } => f
                .debug_struct("SessionDebugReport")
                .field("req_id", req_id)
                .field("session_id", session_id)
                .field("payload_len", &payload_json.len())
                .finish(),
        }
    }
}

pub type ResumeToken = [u8; 16];

#[derive(Encode, Decode, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub struct Reclaim {
    #[n(0)]
    pub code: u32,
    #[cbor(n(1), with = "minicbor::bytes")]
    pub secret: [u8; 16],
}

impl std::fmt::Debug for Reclaim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reclaim")
            .field("code", &self.code)
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

#[derive(Encode, Decode, Debug, Clone)]
pub enum ConnectOutcome {
    #[n(0)]
    Granted(#[n(0)] SessionGrant),
    #[n(1)]
    Denied(#[n(0)] ConnectError),
}

impl ConnectOutcome {
    pub fn into_result(self) -> Result<SessionGrant, ConnectError> {
        match self {
            Self::Granted(g) => Ok(g),
            Self::Denied(e) => Err(e),
        }
    }
}

#[derive(Encode, Decode, Clone)]
pub enum ServerMsg {
    #[n(10)]
    WakeLan {
        #[n(0)]
        request: u64,
        #[n(1)]
        target: WakeNetwork,
    },
    #[n(0)]
    Registered {
        #[n(0)]
        code: u32,
        #[cbor(n(1), with = "minicbor::bytes")]
        secret: [u8; 16],
    },
    #[n(1)]
    ConnectResult {
        #[n(0)]
        req_id: u32,
        #[n(1)]
        outcome: ConnectOutcome,
    },
    #[n(2)]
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
        #[n(5)]
        same_account: bool,
        #[n(6)]
        relays: Vec<RelayAssignment>,
    },
    #[n(3)]
    HostOnline {
        #[n(0)]
        code: u32,
    },
    #[n(4)]
    Rekeyed {
        #[cbor(n(0), with = "minicbor::bytes")]
        secret: [u8; 16],
    },
    #[n(5)]
    AuthResult {
        #[n(0)]
        account: Option<AccountInfo>,
    },
    #[n(6)]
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
    #[n(7)]
    DeviceUnbound {
        #[n(0)]
        device_id: String,
    },
    #[n(8)]
    RelayNodes {
        #[n(0)]
        nodes: Vec<RelayNodeSummary>,
    },
    #[n(9)]
    SessionDebugRequest {
        #[n(0)]
        req_id: u32,
        #[n(1)]
        session_id: u64,
    },
}

impl std::fmt::Debug for ServerMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WakeLan { .. } => f.write_str("WakeLan"),
            Self::Registered { code, .. } => f
                .debug_struct("Registered")
                .field("code", code)
                .field("secret", &"[REDACTED]")
                .finish(),
            Self::ConnectResult { req_id, outcome } => f
                .debug_struct("ConnectResult")
                .field("req_id", req_id)
                .field("outcome", outcome)
                .finish(),
            Self::Incoming {
                session_id,
                peer,
                observed,
                init,
                file_limit,
                same_account,
                relays,
            } => f
                .debug_struct("Incoming")
                .field("session_id", session_id)
                .field("peer", peer)
                .field("observed", observed)
                .field("init_len", &init.len())
                .field("file_limit", file_limit)
                .field("same_account", same_account)
                .field("relays", relays)
                .finish(),
            Self::HostOnline { code } => f.debug_struct("HostOnline").field("code", code).finish(),
            Self::Rekeyed { .. } => f
                .debug_struct("Rekeyed")
                .field("secret", &"[REDACTED]")
                .finish(),
            Self::AuthResult { account } => f
                .debug_struct("AuthResult")
                .field("account", account)
                .finish(),
            Self::DeviceStatus {
                device_id,
                code,
                online,
                name,
                os,
            } => f
                .debug_struct("DeviceStatus")
                .field("device_id", device_id)
                .field("code", code)
                .field("online", online)
                .field("name", name)
                .field("os", os)
                .finish(),
            Self::DeviceUnbound { device_id } => f
                .debug_struct("DeviceUnbound")
                .field("device_id", device_id)
                .finish(),
            Self::RelayNodes { nodes } => f
                .debug_struct("RelayNodes")
                .field("nodes", nodes)
                .finish(),
            Self::SessionDebugRequest { req_id, session_id } => f
                .debug_struct("SessionDebugRequest")
                .field("req_id", req_id)
                .field("session_id", session_id)
                .finish(),
        }
    }
}

impl ServerMsg {
    pub fn connect_result(req_id: u32, result: Result<SessionGrant, ConnectError>) -> Self {
        let outcome = match result {
            Ok(g) => ConnectOutcome::Granted(g),
            Err(e) => ConnectOutcome::Denied(e),
        };
        ServerMsg::ConnectResult { req_id, outcome }
    }
}

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    #[n(0)]
    pub name: String,
    #[n(1)]
    pub ip: IpAddr,
}

#[derive(Encode, Decode, Clone)]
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
    #[n(6)]
    pub guest_throttled: bool,
    #[n(7)]
    pub relays: Vec<RelayAssignment>,
}

impl std::fmt::Debug for SessionGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionGrant")
            .field("session_id", &self.session_id)
            .field("host_name", &self.host_name)
            .field("host_os", &self.host_os)
            .field("resume", &"[REDACTED]")
            .field("observed", &self.observed)
            .field("file_limit", &self.file_limit)
            .field("guest_throttled", &self.guest_throttled)
            .field("relays", &self.relays)
            .finish()
    }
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
        SessionLimitReached = 7 => "sessionLimitReached",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_connect_errors_keep_their_value() {
        #[derive(minicbor::Encode)]
        enum NewOutcome {
            #[n(1)]
            Denied(#[n(0)] NewError),
        }
        #[derive(minicbor::Encode)]
        enum NewServerMsg {
            #[n(1)]
            ConnectResult {
                #[n(0)]
                req_id: u32,
                #[n(1)]
                outcome: NewOutcome,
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
            outcome: NewOutcome::Denied(NewError::Maintenance),
        })
        .unwrap();
        let m: ServerMsg = minicbor::decode(&wire).unwrap();
        let ServerMsg::ConnectResult {
            req_id: 3,
            outcome,
        } = m
        else {
            panic!("{m:?}")
        };
        assert_eq!(outcome.into_result().unwrap_err(), ConnectError::Unknown(40));
    }
}
