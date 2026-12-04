//! 中心 Ed25519 [`RelayTicket`] 签名与边缘本地零回源验签。

use std::sync::RwLock;

use airhand_proto::framing;
use airhand_proto::relay::{RelayTicket, RelayTicketPayload, TICKET_SIGN_DOMAIN};
use anyhow::{Context, Result, anyhow, bail};
use ring::rand::SystemRandom;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};

const MAX_TICKET_BYTES: usize = 2048;

/// 中心侧中继票据签名器（使用 Ed25519 私钥，可附带轮换窗口期的上一代公钥）。
pub struct TicketSigner {
    pair: Ed25519KeyPair,
    prev_public_key: Option<Vec<u8>>,
}

impl TicketSigner {
    /// 从已持久化的 PKCS#8 私钥恢复；不存在时生成全新 Ed25519 PKCS#8 文档并在返回值第二项带出供写入 `meta` 表。
    pub fn from_pkcs8_or_generate(
        existing_pkcs8: Option<&[u8]>,
        prev_public_key: Option<Vec<u8>>,
    ) -> Result<(Self, Option<Vec<u8>>)> {
        let prev_public_key = prev_public_key.filter(|k| k.len() == 32);
        if let Some(raw) = existing_pkcs8 {
            let pair = Ed25519KeyPair::from_pkcs8(raw)
                .or_else(|_| Ed25519KeyPair::from_pkcs8_maybe_unchecked(raw))
                .map_err(|e| anyhow!("invalid relay ticket Ed25519 PKCS#8 key: {e}"))?;
            return Ok((
                Self {
                    pair,
                    prev_public_key,
                },
                None,
            ));
        }

        let rng = SystemRandom::new();
        let doc = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|e| anyhow!("failed to generate Ed25519 ticket key: {e}"))?;
        let pkcs8_bytes = doc.as_ref().to_vec();
        let pair = Ed25519KeyPair::from_pkcs8(&pkcs8_bytes)
            .map_err(|e| anyhow!("generated PKCS#8 key invalid: {e}"))?;
        Ok((
            Self {
                pair,
                prev_public_key,
            },
            Some(pkcs8_bytes),
        ))
    }

    pub fn sign(&self, payload: &RelayTicketPayload) -> Result<Vec<u8>> {
        let payload_bytes = framing::to_vec(payload);
        let mut msg = Vec::with_capacity(TICKET_SIGN_DOMAIN.len() + payload_bytes.len());
        msg.extend_from_slice(TICKET_SIGN_DOMAIN);
        msg.extend_from_slice(&payload_bytes);
        let sig = self.pair.sign(&msg);
        let signature: [u8; 64] = sig
            .as_ref()
            .try_into()
            .map_err(|_| anyhow!("unexpected Ed25519 signature length"))?;
        let ticket = RelayTicket {
            payload: payload_bytes,
            signature,
        };
        Ok(framing::to_vec(&ticket))
    }

    /// 返回当前及轮换窗口期旧公钥的 64 位小写十六进制编码清单，通过 `NodeWelcome` 下发给边缘节点。
    pub fn public_keys_hex(&self) -> Vec<String> {
        let mut out = vec![hex::encode(self.pair.public_key().as_ref())];
        if let Some(prev) = &self.prev_public_key {
            let encoded = hex::encode(prev);
            if encoded != out[0] {
                out.push(encoded);
            }
        }
        out
    }
}

/// 边缘侧本地验签器：维护中心通过 WSS 下发的公钥集合，无需网络请求即可校验票据。
#[derive(Default)]
pub struct TicketVerifier {
    keys: RwLock<Vec<Vec<u8>>>,
}

impl TicketVerifier {
    pub fn set_public_keys_hex(&self, keys_hex: &[String]) -> Result<()> {
        let mut parsed = Vec::with_capacity(keys_hex.len());
        for raw in keys_hex {
            let bytes = hex::decode(raw.trim()).context("invalid ticket public key hex")?;
            if bytes.len() != 32 {
                bail!("unexpected Ed25519 public key length {}", bytes.len());
            }
            parsed.push(bytes);
        }
        *self.keys.write().unwrap() = parsed;
        Ok(())
    }

    pub fn verify(
        &self,
        raw: &[u8],
        expected_node_id: &str,
        now_unix: i64,
    ) -> Result<RelayTicketPayload> {
        if raw.len() > MAX_TICKET_BYTES {
            bail!("relay ticket exceeds max size");
        }
        let ticket: RelayTicket =
            framing::decode_known(raw).context("malformed RelayTicket wire encoding")?;
        let mut signed = Vec::with_capacity(TICKET_SIGN_DOMAIN.len() + ticket.payload.len());
        signed.extend_from_slice(TICKET_SIGN_DOMAIN);
        signed.extend_from_slice(&ticket.payload);

        let verified = {
            let keys = self.keys.read().unwrap();
            keys.iter().any(|pk| {
                UnparsedPublicKey::new(&ED25519, pk)
                    .verify(&signed, &ticket.signature)
                    .is_ok()
            })
        };
        if !verified {
            bail!("invalid relay ticket signature");
        }

        let payload: RelayTicketPayload =
            framing::decode_known(&ticket.payload).context("malformed RelayTicketPayload")?;
        if payload.node_id != expected_node_id {
            bail!(
                "ticket bound to node '{}' does not match '{}'",
                payload.node_id,
                expected_node_id
            );
        }
        if payload.exp_unix < now_unix {
            bail!("relay ticket expired");
        }
        if !payload.role.is_known() {
            bail!("unknown role in relay ticket");
        }
        Ok(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airhand_proto::Role;

    #[test]
    fn sign_verify_rotation_and_rejections() {
        let (old_signer, _) = TicketSigner::from_pkcs8_or_generate(None, None).unwrap();
        let old_pub = hex::decode(&old_signer.public_keys_hex()[0]).unwrap();
        let (new_signer, pkcs8) =
            TicketSigner::from_pkcs8_or_generate(None, Some(old_pub)).unwrap();
        assert!(pkcs8.is_some());

        let (restored, created) =
            TicketSigner::from_pkcs8_or_generate(pkcs8.as_deref(), None).unwrap();
        assert!(created.is_none());
        assert_eq!(
            restored.public_keys_hex()[0],
            new_signer.public_keys_hex()[0]
        );

        let payload = RelayTicketPayload {
            session_id: 42,
            node_id: "edge-1".into(),
            role: Role::Controller,
            exp_unix: 1000,
            max_relay_kbps: Some(2048),
            file_limit: Some(1_048_576),
            guest_throttled: true,
        };
        let wire = new_signer.sign(&payload).unwrap();

        let verifier = TicketVerifier::default();
        verifier
            .set_public_keys_hex(&new_signer.public_keys_hex())
            .unwrap();

        // Happy path
        let got = verifier.verify(&wire, "edge-1", 995).unwrap();
        assert_eq!(got, payload);

        // Key rotation window: old key ticket still accepted when prev_public_key is present
        let old_wire = old_signer.sign(&payload).unwrap();
        assert_eq!(verifier.verify(&old_wire, "edge-1", 995).unwrap(), payload);

        // Wrong node_id rejected
        assert!(verifier.verify(&wire, "edge-2", 995).is_err());

        // Expired rejected
        assert!(verifier.verify(&wire, "edge-1", 1001).is_err());

        // Tampered signature/payload rejected
        let mut tampered = wire.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x55;
        assert!(verifier.verify(&tampered, "edge-1", 995).is_err());
    }
}
