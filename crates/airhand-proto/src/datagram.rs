pub const HEADER: usize = 9;
pub const AUDIO: u8 = 0;
pub const CONTROL: u8 = 1;
pub const MAX: usize = 1000;

pub fn header(session_id: u64, kind: u8) -> [u8; HEADER] {
    let mut h = [0; HEADER];
    h[..8].copy_from_slice(&session_id.to_le_bytes());
    h[8] = kind;
    h
}

pub fn session(d: &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(*d.first_chunk::<8>()?))
}

pub fn kind(d: &[u8]) -> Option<u8> {
    d.get(8).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datagram_layout() {
        let d = [8, 7, 6, 5, 4, 3, 2, 1, CONTROL, 9];
        assert_eq!(header(0x0102_0304_0506_0708, CONTROL), d[..HEADER]);
        assert_eq!(session(&d), Some(0x0102_0304_0506_0708));
        assert_eq!(kind(&d), Some(CONTROL));
        assert_eq!(session(&d[..7]), None);
        assert_eq!(kind(&d[..8]), None);
    }
}
