use crate::{MAX_BULK_MSG, MAX_CONTROL_MSG, files, handshake, media};

pub const MAX_STREAMS: u8 = 4;
pub const MAX_FRAME_STREAMS: u16 = 256;
pub const MAX_FILE_STREAMS: u16 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionLane {
    Control,
    Bulk,
    Video(u8),
    File,
    PortForward,
}

impl SessionLane {
    const VIDEO_START: u8 = 2;
    const FILE: u8 = Self::VIDEO_START + MAX_STREAMS;
    const PORT_FORWARD: u8 = Self::FILE + 1;
    pub const COUNT: usize = Self::PORT_FORWARD as usize + 1;

    pub const fn number(self) -> u8 {
        match self {
            Self::Control => 0,
            Self::Bulk => 1,
            Self::Video(stream) => {
                assert!(stream < MAX_STREAMS, "no such video stream");
                Self::VIDEO_START + stream
            }
            Self::File => Self::FILE,
            Self::PortForward => Self::PORT_FORWARD,
        }
    }

    pub const fn from_u8(lane: u8) -> Option<Self> {
        match lane {
            0 => Some(Self::Control),
            1 => Some(Self::Bulk),
            Self::FILE => Some(Self::File),
            Self::PORT_FORWARD => Some(Self::PortForward),
            n if n < Self::FILE => Some(Self::Video(n - Self::VIDEO_START)),
            _ => None,
        }
    }

    pub const fn max_frame_size(self) -> usize {
        match self {
            Self::Control => MAX_CONTROL_MSG,
            Self::Bulk => MAX_BULK_MSG,
            Self::Video(_) => media::MAX_VIDEO_PACKET + handshake::SEAL_OVERHEAD,
            Self::File => files::CHUNK + handshake::SEAL_OVERHEAD,
            Self::PortForward => MAX_BULK_MSG,
        }
    }

    pub const fn priority(self) -> i32 {
        match self {
            Self::Control => 10,
            Self::Bulk | Self::Video(_) | Self::PortForward => 1,
            Self::File => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionHeader {
    pub session_id: u64,
    pub lane: SessionLane,
}

impl SessionHeader {
    pub const LEN: usize = 9;

    pub const fn new(session_id: u64, lane: SessionLane) -> Self {
        Self { session_id, lane }
    }

    pub fn encode(self) -> [u8; Self::LEN] {
        let mut b = [0u8; Self::LEN];
        b[..8].copy_from_slice(&self.session_id.to_le_bytes());
        b[8] = self.lane.number();
        b
    }

    pub fn decode(b: &[u8; Self::LEN]) -> Option<Self> {
        let session_id = u64::from_le_bytes(b[..8].try_into().unwrap());
        Some(Self::new(session_id, SessionLane::from_u8(b[8])?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_roundtrip_for_every_lane() {
        let id = 0x0102_0304_0506_0708;
        let mut b = [8, 7, 6, 5, 4, 3, 2, 1, 0];
        for n in 0..=u8::MAX {
            b[8] = n;
            let h = SessionHeader::decode(&b);
            if (n as usize) < SessionLane::COUNT {
                let h = h.unwrap();
                assert_eq!(h.session_id, id);
                assert_eq!(h.lane.number(), n);
                assert_eq!(h.encode(), b);
            } else {
                assert!(h.is_none());
            }
        }
    }
}
