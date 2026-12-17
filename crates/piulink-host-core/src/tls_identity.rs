//! Shared `rustls` mTLS server configuration and persisted Host TLS identity.
//!
//! Used by both the TCP 48011 Display Companion server and the TCP 48012 File
//! Transfer TLS server so client certificate verification and fingerprint
//! matching follow one consistent path.

use crate::config::atomic_write;
use anyhow::{anyhow, Context, Result};
use rustls::client::danger::HandshakeSignatureValid;
use rustls::crypto::CryptoProvider;
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, ServerConfig, SignatureScheme};
use rustls_pki_types::{CertificateDer, UnixTime};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct HostTlsIdentity {
    pub cert_pem: String,
    pub key_pem: String,
    pub fingerprint_sha256_upper: String,
    pub spki_fingerprint_sha256_upper: String,
}

impl HostTlsIdentity {
    /// Generates a fresh in-memory self-signed Host TLS identity.
    pub fn generate() -> Result<Self> {
        let certified = rcgen::generate_simple_self_signed(vec![
            "localhost".to_string(),
            "127.0.0.1".to_string(),
            "::1".to_string(),
            "piulink-host".to_string(),
        ])
        .context("generate host TLS self-signed certificate")?;
        let cert_pem = certified.cert.pem();
        let key_pem = certified.signing_key.serialize_pem();
        let (fp, spki_fp) = compute_pem_cert_and_spki_sha256_upper(&cert_pem)?;
        Ok(Self {
            cert_pem,
            key_pem,
            fingerprint_sha256_upper: fp,
            spki_fingerprint_sha256_upper: spki_fp,
        })
    }

    /// Loads the shared `piulink-stream-host` certificate (`host.pem` / `host-key.pem`)
    /// if present and valid in `dir`.
    pub fn load_stream_cert(dir: &Path) -> Option<Self> {
        Self::try_load_pair(dir, "host.pem", "host-key.pem")
    }

    fn try_load_pair(dir: &Path, cert_name: &str, key_name: &str) -> Option<Self> {
        let cert_path = dir.join(cert_name);
        let key_path = dir.join(key_name);
        if !cert_path.is_file() || !key_path.is_file() {
            return None;
        }
        let cert_pem = fs::read_to_string(&cert_path).ok()?;
        let key_pem = fs::read_to_string(&key_path).ok()?;
        let (fp, spki_fp) = compute_pem_cert_and_spki_sha256_upper(&cert_pem).ok()?;
        build_tls_server_config(&cert_pem, &key_pem).ok()?;
        Some(Self {
            cert_pem,
            key_pem,
            fingerprint_sha256_upper: fp,
            spki_fingerprint_sha256_upper: spki_fp,
        })
    }

    /// Loads or creates a persisted Host TLS identity inside `dir`.
    /// Prefers `host.pem` / `host-key.pem` (shared with `piulink-stream-host`)
    /// so port 48011 and port 48984 present the exact same TLS certificate.
    pub fn load_or_create(dir: &Path) -> Result<Self> {
        for (cert_name, key_name) in [
            ("host.pem", "host-key.pem"),
            ("host-tls-cert.pem", "host-tls-key.pem"),
        ] {
            if let Some(identity) = Self::try_load_pair(dir, cert_name, key_name) {
                return Ok(identity);
            }
        }
        let cert_path = dir.join("host-tls-cert.pem");
        let key_path = dir.join("host-tls-key.pem");
        let generated = Self::generate()?;
        fs::create_dir_all(dir)?;
        atomic_write(&cert_path, generated.cert_pem.as_bytes())?;
        atomic_write(&key_path, generated.key_pem.as_bytes())?;
        Ok(generated)
    }

    pub fn build_server_config(&self) -> Result<Arc<ServerConfig>> {
        build_tls_server_config(&self.cert_pem, &self.key_pem)
    }
}

pub fn compute_cert_sha256_upper(cert: &CertificateDer<'_>) -> String {
    let digest = Sha256::digest(cert.as_ref());
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(out, "{b:02X}");
    }
    out
}

pub fn compute_spki_sha256_upper(cert: &CertificateDer<'_>) -> Result<String> {
    let (_, parsed) = x509_parser::parse_x509_certificate(cert.as_ref())
        .map_err(|_| anyhow!("Failed to parse X.509 certificate for SPKI"))?;
    let digest = Sha256::digest(parsed.tbs_certificate.subject_pki.raw);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(out, "{b:02X}");
    }
    Ok(out)
}

pub fn compute_pem_cert_sha256_upper(cert_pem: &str) -> Result<String> {
    let (fp, _) = compute_pem_cert_and_spki_sha256_upper(cert_pem)?;
    Ok(fp)
}

pub fn compute_pem_cert_and_spki_sha256_upper(cert_pem: &str) -> Result<(String, String)> {
    let mut reader = std::io::Cursor::new(cert_pem.as_bytes());
    let cert = rustls_pemfile::certs(&mut reader)
        .next()
        .ok_or_else(|| anyhow!("No certificate found in PEM"))?
        .context("Failed to parse certificate PEM")?;
    Ok((compute_cert_sha256_upper(&cert), compute_spki_sha256_upper(&cert)?))
}

/// Custom `rustls` client certificate verifier that requests an optional client
/// certificate, verifies that any presented certificate is valid X.509 DER and
/// proves private-key possession via TLS handshake signature verification, while
/// leaving allowlist checks to the server route handler.
#[derive(Debug)]
struct OptionalPinnedClientCertVerifier {
    provider: Arc<CryptoProvider>,
}

impl ClientCertVerifier for OptionalPinnedClientCertVerifier {
    fn offer_client_auth(&self) -> bool {
        true
    }

    fn client_auth_mandatory(&self) -> bool {
        false
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, rustls::Error> {
        let (rem, _) = x509_parser::parse_x509_certificate(end_entity.as_ref())
            .map_err(|_| rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
        if !rem.is_empty() {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::BadEncoding,
            ));
        }
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub fn build_tls_server_config(cert_pem: &str, key_pem: &str) -> Result<Arc<ServerConfig>> {
    let mut cert_reader = std::io::Cursor::new(cert_pem.as_bytes());
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<std::result::Result<Vec<_>, _>>()
        .context("parse server certificate PEM")?;
    if certs.is_empty() {
        return Err(anyhow!("Server certificate PEM is empty"));
    }

    let mut key_reader = std::io::Cursor::new(key_pem.as_bytes());
    let key = rustls_pemfile::private_key(&mut key_reader)
        .context("parse server private key PEM")?
        .ok_or_else(|| anyhow!("Server private key PEM is empty"))?;

    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(OptionalPinnedClientCertVerifier {
        provider: provider.clone(),
    });
    let server_config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("configure TLS protocol versions")?
        .with_client_cert_verifier(verifier)
        .with_single_cert(certs, key)
        .context("build rustls ServerConfig")?;
    Ok(Arc::new(server_config))
}
