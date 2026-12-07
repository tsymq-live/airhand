use minicbor::{Decode, Encode};
use serde::{Deserialize, Serialize};

use crate::cbor::open_enum;

pub const MAX_TERMINALS: usize = 8;
pub const CHUNK: usize = 32 * 1024;
pub const MAX_INPUT: usize = 16 * 1024;
pub const WINDOW: u64 = 128 * 1024;
pub const KEEP: usize = 1024 * 1024;

#[derive(Encode, Decode, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermSize {
    #[n(0)]
    pub cols: u16,
    #[n(1)]
    pub rows: u16,
}

impl TermSize {
    pub fn sanitized(self) -> Self {
        Self {
            cols: self.cols.clamp(1, 1000),
            rows: self.rows.clamp(1, 500),
        }
    }
}

impl Default for TermSize {
    fn default() -> Self {
        Self { cols: 80, rows: 24 }
    }
}

pub type TermToken = [u8; 16];

#[derive(Encode, Decode, Clone, Copy, PartialEq, Eq)]
pub struct Resume {
    #[cbor(n(0), with = "minicbor::bytes")]
    pub token: TermToken,
    #[n(1)]
    pub offset: u64,
}

impl std::fmt::Debug for Resume {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resume")
            .field("token", &"[REDACTED]")
            .field("offset", &self.offset)
            .finish()
    }
}

#[derive(Encode, Decode, Debug, Clone, PartialEq, Eq)]
pub enum TermRequest {
    #[n(0)]
    Open {
        #[n(0)]
        id: u32,
        #[n(1)]
        size: TermSize,
        #[n(2)]
        resume: Option<Resume>,
    },
    #[n(1)]
    Input {
        #[n(0)]
        id: u32,
        #[cbor(n(1), with = "minicbor::bytes")]
        data: Vec<u8>,
    },
    #[n(2)]
    Resize {
        #[n(0)]
        id: u32,
        #[n(1)]
        size: TermSize,
    },
    #[n(3)]
    Ack {
        #[n(0)]
        id: u32,
        #[n(1)]
        offset: u64,
    },
    #[n(4)]
    Close {
        #[n(0)]
        id: u32,
    },
}

impl TermRequest {
    pub fn id(&self) -> u32 {
        match self {
            TermRequest::Open { id, .. }
            | TermRequest::Input { id, .. }
            | TermRequest::Resize { id, .. }
            | TermRequest::Ack { id, .. }
            | TermRequest::Close { id } => *id,
        }
    }
}

#[derive(Encode, Decode, Clone, PartialEq, Eq)]
pub enum TermEvent {
    #[n(0)]
    Opened {
        #[n(0)]
        id: u32,
        #[cbor(n(1), with = "minicbor::bytes")]
        token: TermToken,
        #[n(2)]
        offset: u64,
        #[n(3)]
        resumed: bool,
    },
    #[n(1)]
    Output {
        #[n(0)]
        id: u32,
        #[cbor(n(1), with = "minicbor::bytes")]
        data: Vec<u8>,
    },
    #[n(2)]
    Exited {
        #[n(0)]
        id: u32,
        #[n(1)]
        code: Option<i32>,
    },
    #[n(3)]
    Failed {
        #[n(0)]
        id: u32,
        #[n(1)]
        error: TermError,
        #[n(2)]
        detail: Option<String>,
    },
}

impl std::fmt::Debug for TermEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Opened {
                id,
                offset,
                resumed,
                ..
            } => f
                .debug_struct("Opened")
                .field("id", id)
                .field("token", &"[REDACTED]")
                .field("offset", offset)
                .field("resumed", resumed)
                .finish(),
            Self::Output { id, data } => f
                .debug_struct("Output")
                .field("id", id)
                .field("len", &data.len())
                .finish(),
            Self::Exited { id, code } => f
                .debug_struct("Exited")
                .field("id", id)
                .field("code", code)
                .finish(),
            Self::Failed { id, error, detail } => f
                .debug_struct("Failed")
                .field("id", id)
                .field("error", error)
                .field("detail", detail)
                .finish(),
        }
    }
}

open_enum! {
    pub enum TermError {
        Unavailable = 0 => "unavailable",
        NoUser = 1 => "noUser",
        TooMany = 2 => "tooMany",
        Expired = 3 => "expired",
        SpawnFailed = 4 => "spawnFailed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_roundtrip() {
        let reqs = [
            TermRequest::Open {
                id: 1,
                size: TermSize {
                    cols: 120,
                    rows: 40,
                },
                resume: None,
            },
            TermRequest::Open {
                id: 2,
                size: TermSize::default(),
                resume: Some(Resume {
                    token: [7; 16],
                    offset: 1 << 40,
                }),
            },
            TermRequest::Input {
                id: 1,
                data: b"ls\r".to_vec(),
            },
            TermRequest::Resize {
                id: 1,
                size: TermSize { cols: 80, rows: 24 },
            },
            TermRequest::Ack { id: 1, offset: 99 },
            TermRequest::Close { id: 1 },
        ];
        for r in reqs {
            let back: TermRequest = minicbor::decode(&minicbor::to_vec(&r).unwrap()).unwrap();
            assert_eq!(back, r);
        }
        let events = [
            TermEvent::Opened {
                id: 1,
                token: [1; 16],
                offset: 0,
                resumed: false,
            },
            TermEvent::Output {
                id: 1,
                data: vec![0x1b, b'[', b'm'],
            },
            TermEvent::Exited {
                id: 1,
                code: Some(-1),
            },
            TermEvent::Exited { id: 1, code: None },
            TermEvent::Failed {
                id: 1,
                error: TermError::Unknown(77),
                detail: Some("x".into()),
            },
        ];
        for e in events {
            let back: TermEvent = minicbor::decode(&minicbor::to_vec(&e).unwrap()).unwrap();
            assert_eq!(back, e);
        }
    }

    #[test]
    fn sizes_are_sanitized() {
        assert_eq!(
            TermSize { cols: 0, rows: 0 }.sanitized(),
            TermSize { cols: 1, rows: 1 }
        );
        assert_eq!(
            TermSize {
                cols: 9999,
                rows: 9999
            }
            .sanitized(),
            TermSize {
                cols: 1000,
                rows: 500
            }
        );
        assert_eq!(
            serde_json::to_value(TermSize { cols: 80, rows: 24 }).unwrap(),
            serde_json::json!({ "cols": 80, "rows": 24 })
        );
    }

    #[test]
    fn a_chunk_fits_the_control_lane() {
        let m = crate::session::HostMsg::Terminal(Some(TermEvent::Output {
            id: u32::MAX,
            data: vec![0xff; CHUNK],
        }));
        let n = crate::framing::encode(&m).len() - crate::framing::PREFIX
            + crate::handshake::SEAL_OVERHEAD;
        assert!(n <= crate::MAX_CONTROL_MSG, "{n}");
        let m = crate::session::ControllerMsg::Terminal(Some(TermRequest::Input {
            id: u32::MAX,
            data: vec![0xff; MAX_INPUT],
        }));
        let n = crate::framing::encode(&m).len() - crate::framing::PREFIX
            + crate::handshake::SEAL_OVERHEAD;
        assert!(n <= crate::MAX_CONTROL_MSG, "{n}");
    }
}
