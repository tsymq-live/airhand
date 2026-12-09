use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use tokio_rustls::TlsAcceptor;
use tracing::info;

pub struct Tls {
    pub acceptor: TlsAcceptor,
    pub fingerprint: String,
}

pub fn load_or_generate(cert_path: &Path, key_path: &Path, names: &[String]) -> Result<Tls> {
    let cert_exists = cert_path
        .try_exists()
        .with_context(|| format!("can't inspect the certificate path: {}", cert_path.display()))?;
    let key_exists = key_path
        .try_exists()
        .with_context(|| format!("can't inspect the private key path: {}", key_path.display()))?;
    if !cert_exists || !key_exists {
        info!(
            "no HTTPS certificate found, generating a self-signed one: {}",
            cert_path.display()
        );
        let ck = rcgen::generate_simple_self_signed(names.to_vec())
            .context("can't generate the certificate")?;
        crate::fs_util::write_atomic(cert_path, ck.cert.pem().as_bytes(), false)
            .with_context(|| format!("can't write the certificate: {}", cert_path.display()))?;
        crate::fs_util::write_atomic(key_path, ck.signing_key.serialize_pem().as_bytes(), true)
            .with_context(|| format!("can't write the private key: {}", key_path.display()))?;
    }

    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert_path)
        .with_context(|| format!("can't read the certificate: {}", cert_path.display()))?
        .collect::<Result<_, _>>()
        .context("can't parse the certificate")?;
    anyhow::ensure!(
        !chain.is_empty(),
        "the certificate file is empty: {}",
        cert_path.display()
    );
    let key = PrivateKeyDer::from_pem_file(key_path)
        .with_context(|| format!("can't read the private key: {}", key_path.display()))?;
    build(chain, key)
}

pub fn generate(names: &[String]) -> Result<Tls> {
    let ck = rcgen::generate_simple_self_signed(names.to_vec())
        .context("can't generate the certificate")?;
    let key = PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der());
    build(vec![ck.cert.der().clone()], key.into())
}

fn build(chain: Vec<CertificateDer<'static>>, key: PrivateKeyDer<'static>) -> Result<Tls> {
    let fingerprint = Sha256::digest(chain[0].as_ref())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .context("the certificate and private key don't match")?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Tls {
        acceptor: TlsAcceptor::from(Arc::new(config)),
        fingerprint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_signed() {
        let a = generate(&["localhost".into(), "192.168.1.10".into()]).unwrap();
        assert_eq!(a.fingerprint.len(), 64);

        let dir = std::env::temp_dir().join(format!(
            "airhand-web-tls-{}-{:08x}",
            std::process::id(),
            rand::random::<u32>()
        ));
        let (cert, key) = (dir.join("cert.pem"), dir.join("key.pem"));
        let first = load_or_generate(&cert, &key, &["localhost".into()]).unwrap();
        let again = load_or_generate(&cert, &key, &["localhost".into()]).unwrap();
        assert_eq!(first.fingerprint, again.fingerprint);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&key).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
