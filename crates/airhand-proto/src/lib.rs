pub mod cbor;
pub mod datagram;
pub mod debug;
pub mod files;
pub mod framing;
pub mod handshake;
pub mod media;
pub mod probe;
pub mod relay;
pub mod session;
pub mod signal;
mod stream;
pub mod terminal;

pub use minicbor;
pub use stream::{MAX_FILE_STREAMS, MAX_FRAME_STREAMS, MAX_STREAMS, SessionHeader, SessionLane};

use cbor::open_enum;

pub const SIGNAL_VERSION: u16 = 13;
pub const SESSION_VERSION: u16 = 3;

pub const ALPN: &[u8] = b"airhand/2";
pub const DIRECT_ALPN: &[u8] = b"airhand-direct/2";
pub const RELAY_ALPN: &[u8] = b"airhand-relay/2";
pub const CENTER_NODE_ID: &str = "__center__";

pub const CODE_MIN: u32 = 100_000;
pub const CODE_MAX: u32 = 999_999;
pub const PAIRING_DIGITS: usize = 6;
pub const MAX_SIGNAL_MSG: usize = 64 * 1024;
pub const MAX_CONTROL_MSG: usize = 64 * 1024;
pub const MAX_BULK_MSG: usize = 2 * 1024 * 1024;

open_enum! {
    pub enum Role {
        Host = 0 => "host",
        Controller = 1 => "controller",
    }
}

pub fn format_code(code: u32) -> String {
    let s = format!("{code:06}");
    format!("{} {}", &s[..3], &s[3..])
}

pub fn parse_code(input: &str) -> Option<u32> {
    let digits = digits_of(input)?;
    if digits.len() != 6 {
        return None;
    }
    let code: u32 = digits.parse().ok()?;
    (CODE_MIN..=CODE_MAX).contains(&code).then_some(code)
}

pub fn parse_pairing(input: &str) -> Option<String> {
    let digits = digits_of(input)?;
    (digits.len() == PAIRING_DIGITS).then_some(digits)
}

fn digits_of(input: &str) -> Option<String> {
    let digits: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    digits.chars().all(|c| c.is_ascii_digit()).then_some(digits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_parse() {
        assert_eq!(parse_code("123 456"), Some(123456));
        assert_eq!(parse_code("123-456"), Some(123456));
        assert_eq!(parse_code("012345"), None);
        assert_eq!(parse_code("12345"), None);
        assert_eq!(parse_code("12345a"), None);
        assert_eq!(format_code(123456), "123 456");
        assert_eq!(parse_pairing("012 345").as_deref(), Some("012345"));
        assert_eq!(parse_pairing("01234"), None);
        assert_eq!(parse_pairing("01234x"), None);
    }
}
