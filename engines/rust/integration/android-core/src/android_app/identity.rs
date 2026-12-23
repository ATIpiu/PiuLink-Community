//! Pure-Rust Android client TLS identity loader & generator.
//!
//! Seamlessly reads both legacy Android DER (`client.crt` / `client.key`) and PEM formats
//! so upgrading from the legacy Java APK preserves all existing host pairings 100%.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use base64::Engine;
use piulink_client_core::generate_client_identity;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme};
use sha2::{Digest, Sha256};

#[derive(Clone)]
pub struct AndroidIdentity {
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
    pub cert_pem: Vec<u8>,
    pub fingerprint_sha256: String,
    pub unique_id: String,
}

impl AndroidIdentity {
    pub fn load_or_create(data_dir: &Path) -> Result<Self> {
        fs::create_dir_all(data_dir)
            .with_context(|| format!("create data dir {}", data_dir.display()))?;

        let unique_id = load_or_create_unique_id(data_dir)?;
        let cert_path = data_dir.join("client.crt");
        let key_path = data_dir.join("client.key");

        if cert_path.is_file() && key_path.is_file() {
            let raw_cert = fs::read(&cert_path)
                .with_context(|| format!("read {}", cert_path.display()))?;
            let raw_key = fs::read(&key_path)
                .with_context(|| format!("read {}", key_path.display()))?;
            if let Ok((cert_der, key_der)) = decode_cert_and_key(&raw_cert, &raw_key) {
                return Ok(Self::from_der(cert_der, key_der, unique_id));
            }
        }

        let generated = generate_client_identity(None, None)
            .map_err(|e| anyhow::anyhow!("generate_client_identity failed: {e}"))?;
        let (cert_der, key_der) =
            decode_cert_and_key(&generated.cert_pem, &generated.pkcs8_der)?;

        // Write key first, then cert (atomic order matching AndroidCryptoProvider)
        write_atomic(&key_path, &key_der)?;
        write_atomic(&cert_path, &cert_der)?;

        Ok(Self::from_der(cert_der, key_der, unique_id))
    }

    fn from_der(cert_der: Vec<u8>, key_der: Vec<u8>, unique_id: String) -> Self {
        let cert_pem = der_to_pem(&cert_der, "CERTIFICATE");
        let fingerprint_sha256 = sha256_hex(&cert_der);
        Self {
            cert_der,
            key_der,
            cert_pem,
            fingerprint_sha256,
            unique_id,
        }
    }

    pub fn build_tls_config(
        &self,
        expected_server_cert_der: Option<&[u8]>,
    ) -> Result<Arc<ClientConfig>> {
        let expected_sha256 = match expected_server_cert_der {
            Some(der) if der.is_empty() => {
                bail!("expected server certificate DER is empty");
            }
            Some(der) => Some(sha256_bytes(der)),
            None => None,
        };
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cert_chain = vec![CertificateDer::from(self.cert_der.clone())];
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key_der.clone()));
        let verifier = Arc::new(PinnedOrSelfSignedVerifier { expected_sha256 });

        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .context("configure TLS protocol versions")?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_auth_cert(cert_chain, key)
            .context("configure mTLS client certificate")?;

        Ok(Arc::new(config))
    }
}

fn load_or_create_unique_id(data_dir: &Path) -> Result<String> {
    let uid_path = data_dir.join("piulink_unique_id.txt");
    if let Ok(text) = fs::read_to_string(&uid_path) {
        let trimmed = text.trim();
        if trimmed.len() == 16 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(trimmed.to_ascii_lowercase());
        }
    }
    let mut bytes = [0u8; 8];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut bytes);
    let uid: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let _ = write_atomic(&uid_path, uid.as_bytes());
    Ok(uid)
}

fn decode_cert_and_key(raw_cert: &[u8], raw_key: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    let cert_der = if raw_cert.starts_with(b"-----BEGIN") {
        let mut reader = std::io::Cursor::new(raw_cert);
        let certs: Vec<CertificateDer<'static>> =
            rustls_pemfile::certs(&mut reader).collect::<std::result::Result<_, _>>()?;
        certs
            .into_iter()
            .next()
            .map(|c| c.to_vec())
            .ok_or_else(|| anyhow::anyhow!("empty PEM certificate"))?
    } else {
        if raw_cert.is_empty() {
            bail!("empty DER certificate");
        }
        raw_cert.to_vec()
    };

    let key_der = if raw_key.starts_with(b"-----BEGIN") {
        let mut reader = std::io::Cursor::new(raw_key);
        let key = rustls_pemfile::private_key(&mut reader)?
            .ok_or_else(|| anyhow::anyhow!("empty PEM private key"))?;
        key.secret_der().to_vec()
    } else {
        if raw_key.is_empty() {
            bail!("empty DER private key");
        }
        raw_key.to_vec()
    };

    Ok((cert_der, key_der))
}

pub fn der_to_pem(der: &[u8], label: &str) -> Vec<u8> {
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = String::with_capacity(b64.len() + 80);
    out.push_str("-----BEGIN ");
    out.push_str(label);
    out.push_str("-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        out.push('\n');
    }
    out.push_str("-----END ");
    out.push_str(label);
    out.push_str("-----\n");
    out.into_bytes()
}

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    sha256_bytes(data)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect()
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data).with_context(|| format!("write temp {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("rename to {}", path.display()))?;
    Ok(())
}

#[derive(Debug)]
struct PinnedOrSelfSignedVerifier {
    expected_sha256: Option<[u8; 32]>,
}

impl ServerCertVerifier for PinnedOrSelfSignedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, TlsError> {
        if let Some(expected) = self.expected_sha256 {
            let actual = sha256_bytes(end_entity.as_ref());
            if actual != expected {
                return Err(TlsError::General(
                    "server certificate fingerprint mismatch".into(),
                ));
            }
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        let algs = rustls::crypto::ring::default_provider().signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, cert, dss, &algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        let algs = rustls::crypto::ring::default_provider().signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, cert, dss, &algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}
