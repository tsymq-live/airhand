#![no_main]

use airhand_proto::SessionHeader;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(b) = <&[u8; SessionHeader::LEN]>::try_from(data)
        && let Some(h) = SessionHeader::decode(b)
    {
        assert_eq!(h.encode()[..14], b[..14]);
    }
});
