use airhand_proto::signal::ResumeToken;
use sha2::{Digest, Sha256};

use super::Broker;
use crate::codes::Owner;

#[derive(Clone, Copy)]
pub(super) struct Secrets {
    pub(super) cur: [u8; 16],
    pub(super) prev: Option<[u8; 16]>,
}

impl Secrets {
    pub(super) fn new(cur: [u8; 16]) -> Self {
        Self { cur, prev: None }
    }

    pub(super) fn owner(&self, secret: &[u8; 16]) -> Owner {
        if ct_eq(&self.cur, secret) {
            Owner::Current
        } else if self.prev.is_some_and(|p| ct_eq(&p, secret)) {
            Owner::Previous
        } else {
            Owner::Other
        }
    }
}

fn token_proof(key: &[u8; 32], code: u32) -> [u8; 8] {
    let mac = hmac_sha256(key, &[b"airhand resume proof v1\0", &code.to_le_bytes()]);
    mac[..8].try_into().unwrap()
}

fn token_auth(code: u32, secret: &[u8; 16]) -> [u8; 8] {
    let mut h = Sha256::new();
    h.update(b"airhand resume token v2\0");
    h.update(code.to_le_bytes());
    h.update(secret);
    h.finalize()[..8].try_into().unwrap()
}

pub(super) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= std::hint::black_box(x ^ y);
    }
    std::hint::black_box(diff) == 0
}

pub(super) fn hmac_sha256(key: &[u8; 32], parts: &[&[u8]]) -> [u8; 32] {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for (i, k) in key.iter().enumerate() {
        ipad[i] ^= k;
        opad[i] ^= k;
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    for p in parts {
        inner.update(p);
    }
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner.finalize());
    outer.finalize().into()
}

fn secret_mac(key: &[u8; 32], code: u32, nonce: &[u8]) -> [u8; 8] {
    let mac = hmac_sha256(
        key,
        &[b"airhand code secret v1\0", &code.to_le_bytes(), nonce],
    );
    mac[..8].try_into().unwrap()
}

impl Broker {
    pub(super) fn resume_token(&self, code: u32, secret: &[u8; 16]) -> ResumeToken {
        let mut t = [0u8; 16];
        t[..8].copy_from_slice(&token_proof(&self.key, code));
        t[8..].copy_from_slice(&token_auth(code, secret));
        t
    }

    pub(super) fn vouches(&self, code: u32, token: &ResumeToken) -> bool {
        ct_eq(&token[..8], &token_proof(&self.key, code))
    }

    pub(super) fn issue_secret(&self, code: u32) -> [u8; 16] {
        let nonce: [u8; 8] = rand::random();
        let mut s = [0u8; 16];
        s[..8].copy_from_slice(&nonce);
        s[8..].copy_from_slice(&secret_mac(&self.key, code, &nonce));
        s
    }

    pub(super) fn issued_here(&self, code: u32, secret: &[u8; 16]) -> bool {
        ct_eq(&secret[8..], &secret_mac(&self.key, code, &secret[..8]))
    }
}
