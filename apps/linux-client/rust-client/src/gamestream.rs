//! Pure-Rust GameStream HTTP/HTTPS client using `piulink-client-core`.
//!
//! Handles `/serverinfo`, `/applist`, `/launch`, `/resume`, `/cancel` (quit),
//! client TLS identity generation & persistence, and negotiated stream launch params.

use anyhow::{bail, Context, Result};
use piulink_client_app::{prefs::ResolutionMode, StreamPrefs};
use piulink_client_core::{
    certificates_from_pem, child_text, generate_client_identity, parse_server_info, Endpoint,
    HostServerInfo, GAMESTREAM_PORT,
};
use rand::{rngs::OsRng, RngCore};
use roxmltree::Document;
use rustls::pki_types::ServerName;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use zeroize::Zeroizing;

use crate::companion::connect_with_timeout;
use crate::player::PlayerLaunchConfig;

const MAX_XML_BYTES: usize = 256 * 1024;
const CLIENT_UNIQUE_ID: &str = "0123456789ABCDEF";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteApp {
    pub id: u32,
    pub title: String,
    pub is_hdr_supported: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostServerSummary {
    pub host: String,
    pub http_port: u16,
    pub https_port: u16,
    pub unique_id: String,
    pub hostname: Option<String>,
    pub app_version: Option<String>,
    pub gfe_version: Option<String>,
    pub paired: bool,
    pub current_game: u32,
    pub server_codec_modes: Option<u32>,
    pub companion_port: u16,
}

#[derive(Debug, Clone)]
pub struct ClientIdentity {
    pub cert_pem: Vec<u8>,
    pub key_pem: Vec<u8>,
    pub fingerprint: String,
}

impl ClientIdentity {
    pub fn load_or_create(identity_dir: &Path) -> Result<Self> {
        let cert_path = identity_dir.join("client.crt");
        let key_path = identity_dir.join("client.key");
        if cert_path.is_file() && key_path.is_file() {
            let cert_pem = fs::read(&cert_path)
                .with_context(|| format!("read client cert {}", cert_path.display()))?;
            let key_pem = fs::read(&key_path)
                .with_context(|| format!("read client key {}", key_path.display()))?;
            let fp = cert_fingerprint_hex(&cert_pem)?;
            return Ok(Self {
                cert_pem,
                key_pem,
                fingerprint: fp,
            });
        }
        fs::create_dir_all(identity_dir)?;
        let generated = generate_client_identity(None, None)
            .map_err(|e| anyhow::anyhow!("generate client TLS identity: {e}"))?;
        write_private_file(&cert_path, &generated.cert_pem, 0o644)?;
        write_private_file(&key_path, generated.pkcs8_pem.as_slice(), 0o600)?;
        let fp = cert_fingerprint_hex(&generated.cert_pem)?;
        Ok(Self {
            cert_pem: generated.cert_pem,
            key_pem: generated.pkcs8_pem.to_vec(),
            fingerprint: fp,
        })
    }

    pub fn rustls_config(&self, pinned_host_sha256: Option<[u8; 32]>) -> Result<Arc<rustls::ClientConfig>> {
        let Some(expected) = pinned_host_sha256 else {
            bail!("TLS server certificate SHA-256 fingerprint pin is required");
        };
        if expected == [0u8; 32] {
            bail!("TLS server certificate SHA-256 fingerprint pin must be non-zero");
        }
        let certs = certificates_from_pem(&self.cert_pem)
            .map_err(|_| anyhow::anyhow!("parse client cert PEM failed"))?;
        let mut key_reader = std::io::Cursor::new(&self.key_pem);
        let key = rustls_pemfile::private_key(&mut key_reader)
            .context("parse client private key PEM")?
            .ok_or_else(|| anyhow::anyhow!("no private key found in client.key"))?;

        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let algorithms = provider.signature_verification_algorithms;
        let builder = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .context("configure rustls protocol versions")?;

        let verifier = Arc::new(FingerprintOrSelfSignedVerifier {
            expected_sha256: Some(expected),
            algorithms,
        });
        let config = builder
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_auth_cert(certs, key)
            .context("configure mTLS")?;
        Ok(Arc::new(config))
    }
}

#[derive(Debug)]
struct FingerprintOrSelfSignedVerifier {
    expected_sha256: Option<[u8; 32]>,
    algorithms: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl FingerprintOrSelfSignedVerifier {
    fn verify_spki_fallback(
        &self,
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
        payload: &[u8],
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        let (_, parsed) = x509_parser::parse_x509_certificate(cert.as_ref())
            .map_err(|_| rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
        let key_bytes = parsed
            .tbs_certificate
            .subject_pki
            .subject_public_key
            .data
            .as_ref();
        let candidates = self
            .algorithms
            .mapping
            .iter()
            .find(|(scheme, _)| *scheme == dss.scheme)
            .map(|(_, list)| *list)
            .ok_or(rustls::Error::PeerIncompatible(
                rustls::PeerIncompatible::NoSignatureSchemesInCommon,
            ))?;
        for alg in candidates {
            if alg.verify_signature(key_bytes, payload, dss.signature()).is_ok() {
                return Ok(rustls::client::danger::HandshakeSignatureValid::assertion());
            }
        }
        Err(rustls::Error::InvalidCertificate(
            rustls::CertificateError::BadSignature,
        ))
    }
}

impl rustls::client::danger::ServerCertVerifier for FingerprintOrSelfSignedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        use subtle::ConstantTimeEq;
        let Some(expected) = self.expected_sha256 else {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ));
        };
        if expected == [0u8; 32] {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ));
        }
        let (_, parsed) = x509_parser::parse_x509_certificate(end_entity.as_ref())
            .map_err(|_| rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
        let Ok(asn1_now) = x509_parser::time::ASN1Time::from_timestamp(now.as_secs() as i64) else {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::Other(rustls::OtherError(Arc::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "invalid current timestamp",
                )))),
            ));
        };
        if !parsed.validity().is_valid_at(asn1_now) {
            let err = if asn1_now > parsed.validity().not_after {
                rustls::CertificateError::Expired
            } else {
                rustls::CertificateError::NotValidYet
            };
            return Err(rustls::Error::InvalidCertificate(err));
        }
        let cert_digest = Sha256::digest(end_entity.as_ref());
        let cert_match = bool::from(cert_digest.as_slice().ct_eq(&expected));
        let spki_digest = Sha256::digest(parsed.tbs_certificate.subject_pki.raw);
        let spki_match = bool::from(spki_digest.as_slice().ct_eq(&expected));
        if !cert_match && !spki_match {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ));
        }
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        match rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms) {
            Ok(ok) => Ok(ok),
            Err(
                err @ (rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature)
                | rustls::Error::PeerMisbehaved(_)
                | rustls::Error::PeerIncompatible(_)),
            ) => Err(err),
            Err(_) => self.verify_spki_fallback(cert, dss, message),
        }
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        if !matches!(
            dss.scheme,
            rustls::SignatureScheme::RSA_PSS_SHA256
                | rustls::SignatureScheme::RSA_PSS_SHA384
                | rustls::SignatureScheme::RSA_PSS_SHA512
                | rustls::SignatureScheme::ECDSA_NISTP256_SHA256
                | rustls::SignatureScheme::ECDSA_NISTP384_SHA384
                | rustls::SignatureScheme::ECDSA_NISTP521_SHA512
                | rustls::SignatureScheme::ED25519
                | rustls::SignatureScheme::ED448
        ) {
            return Err(rustls::Error::PeerMisbehaved(
                rustls::PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme,
            ));
        }
        match rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms) {
            Ok(ok) => Ok(ok),
            Err(
                err @ (rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature)
                | rustls::Error::PeerMisbehaved(_)
                | rustls::Error::PeerIncompatible(_)),
            ) => Err(err),
            Err(_) => self.verify_spki_fallback(cert, dss, message),
        }
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

pub fn der_to_pem_cert(der: &[u8]) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let b64 = STANDARD.encode(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        if let Ok(line) = std::str::from_utf8(chunk) {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

pub(crate) fn write_private_file(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        fs::write(path, bytes)?;
        Ok(())
    }
}

pub fn cert_pem_fingerprint_bytes(pem: &str) -> Option<[u8; 32]> {
    let certs = certificates_from_pem(pem.as_bytes()).ok()?;
    let der = certs.first()?;
    let digest = Sha256::digest(der.as_ref());
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Some(out)
}

/// Computes the uppercase-hex-compatible SHA-256 of the certificate's SubjectPublicKeyInfo (SPKI),
/// matching Companion TCP Marker `0x02` and `piulink-device-access-v1` transcripts across all hosts.
pub fn cert_pem_spki_fingerprint_bytes(pem: &str) -> Option<[u8; 32]> {
    let certs = certificates_from_pem(pem.as_bytes()).ok()?;
    let der = certs.first()?;
    let (_, parsed) = x509_parser::parse_x509_certificate(der.as_ref()).ok()?;
    let digest = Sha256::digest(parsed.tbs_certificate.subject_pki.raw);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Some(out)
}

fn cert_fingerprint_hex(pem: &[u8]) -> Result<String> {
    let certs =
        certificates_from_pem(pem).map_err(|_| anyhow::anyhow!("decode PEM cert failed"))?;
    let der = certs
        .first()
        .ok_or_else(|| anyhow::anyhow!("empty certificate chain"))?;
    let digest = Sha256::digest(der.as_ref());
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02X}");
    }
    Ok(out)
}

pub fn parse_hex_fingerprint(hex: &str) -> Option<[u8; 32]> {
    let cleaned = hex.trim();
    if cleaned.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&cleaned[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn http_get_raw<S: Read + Write>(stream: &mut S, host_header: &str, path: &str) -> Result<String> {
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\nUser-Agent: PiuLink-Linux/0.2\r\n\r\n"
    );
    stream.write_all(req.as_bytes())?;
    stream.flush()?;

    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len() + n > MAX_XML_BYTES + 16384 {
                    bail!("GameStream HTTP response exceeded limit");
                }
                raw.extend_from_slice(&buf[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(err) => return Err(err.into()),
        }
    }

    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| anyhow::anyhow!("malformed HTTP response (missing header separator)"))?;
    let headers = String::from_utf8_lossy(&raw[..split]);
    let status_line = headers.lines().next().unwrap_or("");
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if !(200..300).contains(&status_code) {
        bail!("GameStream HTTP error {status_code}: {status_line}");
    }

    let body_bytes = &raw[split + 4..];
    let is_chunked = headers.lines().any(|l| {
        let lower = l.to_ascii_lowercase();
        lower.starts_with("transfer-encoding:") && lower.contains("chunked")
    });
    let decoded = if is_chunked {
        decode_chunked(body_bytes)?
    } else {
        body_bytes.to_vec()
    };
    Ok(String::from_utf8_lossy(&decoded).to_string())
}

fn decode_chunked(mut input: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let Some(pos) = input.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let len_str = std::str::from_utf8(&input[..pos])
            .unwrap_or("0")
            .split(';')
            .next()
            .unwrap_or("0")
            .trim();
        let len = usize::from_str_radix(len_str, 16).unwrap_or(0);
        input = &input[pos + 2..];
        if len == 0 {
            break;
        }
        if input.len() < len {
            out.extend_from_slice(input);
            break;
        }
        out.extend_from_slice(&input[..len]);
        input = &input[len..];
        if input.starts_with(b"\r\n") {
            input = &input[2..];
        }
    }
    Ok(out)
}

fn http_get_plain(host: &str, port: u16, path: &str, timeout: Duration) -> Result<String> {
    let mut stream = connect_with_timeout(host, port, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let host_header = format!("{host}:{port}");
    http_get_raw(&mut stream, &host_header, path)
}

fn https_get_mtls(
    host: &str,
    https_port: u16,
    path: &str,
    identity: &ClientIdentity,
    pinned_fp: Option<[u8; 32]>,
    timeout: Duration,
) -> Result<String> {
    let tcp = connect_with_timeout(host, https_port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;

    let cfg = identity.rustls_config(pinned_fp)?;
    let server_name = ServerName::try_from(host.to_string())
        .or_else(|_| ServerName::try_from("localhost".to_string()))
        .map_err(|e| anyhow::anyhow!("invalid TLS server name: {e}"))?;
    let conn = rustls::ClientConnection::new(cfg, server_name)
        .context("initialize rustls ClientConnection")?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);
    let host_header = format!("{host}:{https_port}");
    http_get_raw(&mut tls, &host_header, path)
}

/// Fetches `/serverinfo` over HTTP from a PiuLink/Sunshine Host.
pub fn fetch_server_info(host: &str, http_port: u16, timeout: Duration) -> Result<HostServerSummary> {
    let port = if http_port == 0 {
        GAMESTREAM_PORT
    } else {
        http_port
    };
    let body = http_get_plain(host, port, "/serverinfo", timeout)?;
    let parsed: HostServerInfo =
        parse_server_info(&body).map_err(|e| anyhow::anyhow!("parse /serverinfo XML: {e}"))?;
    let https_port = parsed.https_port.unwrap_or_else(|| port.saturating_sub(5));
    let companion_port = 48011;

    Ok(HostServerSummary {
        host: host.to_string(),
        http_port: port,
        https_port,
        unique_id: parsed.unique_id,
        hostname: if parsed.hostname.is_empty() {
            None
        } else {
            Some(parsed.hostname)
        },
        app_version: if parsed.app_version.is_empty() {
            None
        } else {
            Some(parsed.app_version)
        },
        gfe_version: parsed.gfe_version,
        paired: parsed.pair_status,
        current_game: parsed.current_game,
        server_codec_modes: if parsed.server_codec_mode_support == 0 {
            None
        } else {
            Some(parsed.server_codec_mode_support)
        },
        companion_port,
    })
}

/// Fetches `/applist` strictly over pinned mTLS HTTPS (never falling back to plaintext HTTP).
pub fn fetch_app_list(
    host: &str,
    _http_port: u16,
    https_port: u16,
    identity: &ClientIdentity,
    pinned_fp: Option<[u8; 32]>,
    timeout: Duration,
) -> Result<Vec<RemoteApp>> {
    let path = format!(
        "/applist?uniqueid={CLIENT_UNIQUE_ID}&uuid={}",
        uuid::Uuid::new_v4().simple()
    );
    let body = https_get_mtls(host, https_port, &path, identity, pinned_fp, timeout)?;
    parse_app_list_xml(&body)
}

pub fn parse_app_list_xml(xml: &str) -> Result<Vec<RemoteApp>> {
    let doc = Document::parse(xml).map_err(|e| anyhow::anyhow!("parse /applist XML: {e}"))?;
    let root = doc.root_element();
    if let Some(code) = root.attribute("status_code") {
        if code != "200" {
            let msg = root.attribute("status_message").unwrap_or("unknown error");
            bail!("Host returned applist status {code}: {msg}");
        }
    }
    let mut apps = Vec::new();
    for node in root.children().filter(|n| n.has_tag_name("App")) {
        let Some(id) = child_text(node, "ID").and_then(|s| s.trim().parse::<u32>().ok()) else {
            continue;
        };
        let title = child_text(node, "AppTitle")
            .unwrap_or("Desktop")
            .trim()
            .to_string();
        let is_hdr_supported = child_text(node, "IsHdrSupported")
            .map(|s| s.trim() == "1")
            .unwrap_or(false);
        apps.push(RemoteApp {
            id,
            title,
            is_hdr_supported,
        });
    }
    Ok(apps)
}

/// Normalizes a candidate `(width, height)` into valid even stream dimensions within
/// `[StreamPrefs::MIN_DIMENSION..=StreamPrefs::MAX_DIMENSION]`.
pub fn normalize_stream_dimension(width: u32, height: u32) -> Option<(u32, u32)> {
    if width < StreamPrefs::MIN_DIMENSION || height < StreamPrefs::MIN_DIMENSION {
        return None;
    }
    let w = (width.min(StreamPrefs::MAX_DIMENSION) / 2) * 2;
    let h = (height.min(StreamPrefs::MAX_DIMENSION) / 2) * 2;
    if w >= StreamPrefs::MIN_DIMENSION && h >= StreamPrefs::MIN_DIMENSION {
        Some((w, h))
    } else {
        None
    }
}

/// Best-effort runtime probe of the active Linux client display resolution for `MatchClient`
/// when no live WebView/window size was supplied (e.g. CLI launches).
pub fn detect_current_client_screen_size() -> Option<(u32, u32)> {
    #[cfg(target_os = "linux")]
    {
        if let Some(dim) = probe_xrandr_current_screen_size() {
            return Some(dim);
        }
        if let Some(dim) = probe_wlr_randr_screen_size() {
            return Some(dim);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn parse_wxh_token(token: &str) -> Option<(u32, u32)> {
    let cleaned = token.trim().trim_end_matches([',', '*', '+']);
    let (w_str, h_str) = cleaned.split_once('x')?;
    let w: u32 = w_str.parse().ok()?;
    let h: u32 = h_str.parse().ok()?;
    normalize_stream_dimension(w, h)
}

#[cfg(target_os = "linux")]
fn probe_xrandr_current_screen_size() -> Option<(u32, u32)> {
    let output = std::process::Command::new("xrandr")
        .arg("--current")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut fallback_connected = None;
    for line in text.lines() {
        if !line.contains(" connected") {
            continue;
        }
        let is_primary = line.contains(" primary ");
        for token in line.split_whitespace() {
            if let Some((dim_part, _)) = token.split_once('+') {
                if let Some(dim) = parse_wxh_token(dim_part) {
                    if is_primary {
                        return Some(dim);
                    }
                    if fallback_connected.is_none() {
                        fallback_connected = Some(dim);
                    }
                    break;
                }
            }
        }
    }
    fallback_connected
}

#[cfg(target_os = "linux")]
fn probe_wlr_randr_screen_size() -> Option<(u32, u32)> {
    let output = std::process::Command::new("wlr-randr").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        if line.contains("(current)") {
            for token in line.split_whitespace() {
                if let Some(dim) = parse_wxh_token(token) {
                    return Some(dim);
                }
            }
        }
    }
    None
}

/// Resolves the effective `(width, height)` for a stream launch.
///
/// When `prefs.resolution_mode == ResolutionMode::MatchClient`, dynamically uses the current
/// client screen size (from `live_client_size` or OS display probe) instead of stale saved
/// `prefs.width`/`prefs.height`, falling back to normalized saved dimensions or `1920x1080`.
pub fn resolve_effective_stream_resolution(
    prefs: &StreamPrefs,
    live_client_size: Option<(u32, u32)>,
) -> (u32, u32) {
    if prefs.resolution_mode == ResolutionMode::MatchClient {
        if let Some((w, h)) = live_client_size.and_then(|(w, h)| normalize_stream_dimension(w, h)) {
            return (w, h);
        }
        if let Some(dim) = detect_current_client_screen_size() {
            return dim;
        }
        return normalize_stream_dimension(prefs.width, prefs.height).unwrap_or((1920, 1080));
    }
    (prefs.width, prefs.height)
}

#[allow(clippy::too_many_arguments)]
pub fn build_launch_request_path(
    verb: &str,
    request_uuid: &str,
    app_id: u32,
    width: u32,
    height: u32,
    fps: u32,
    key_hex: &str,
    ri_key_id: i32,
    hdr_enabled: bool,
    surround: u32,
    prepared_request_id: Option<&str>,
) -> String {
    build_launch_request_path_with_options(
        verb,
        request_uuid,
        app_id,
        width,
        height,
        fps,
        key_hex,
        ri_key_id,
        hdr_enabled,
        surround,
        true,
        false,
        prepared_request_id,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_launch_request_path_with_options(
    verb: &str,
    request_uuid: &str,
    app_id: u32,
    width: u32,
    height: u32,
    fps: u32,
    key_hex: &str,
    ri_key_id: i32,
    hdr_enabled: bool,
    surround: u32,
    optimize_game_settings: bool,
    play_audio_on_host: bool,
    prepared_request_id: Option<&str>,
) -> String {
    let hdr_q = if hdr_enabled { "&hdrMode=1" } else { "" };
    let sops = if optimize_game_settings { 1 } else { 0 };
    let local_audio = if play_audio_on_host { 1 } else { 0 };
    let prepared_q = prepared_request_id
        .map(|id| format!("&piulinkPrepared={id}"))
        .unwrap_or_default();
    format!(
        "/{verb}?uniqueid={CLIENT_UNIQUE_ID}&uuid={request_uuid}&appid={app_id}&mode={width}x{height}x{fps}&additionalStates=1&sops={sops}&rikey={key_hex}&rikeyid={ri_key_id}{hdr_q}&localAudioPlayMode={local_audio}&continuousAudio=1&surroundAudioInfo={surround}&remoteControllersBitmap=1&gcmap=1&gcpersist=1&corever=1{prepared_q}",
    )
}

/// Negotiates `/launch` or `/resume` with the Host and builds a `PlayerLaunchConfig`
/// ready to pass to `piulink-linux-player --stdin-config`.
pub fn negotiate_stream_launch(
    host: &str,
    http_port: u16,
    https_port: u16,
    app_id: u32,
    app_title: &str,
    prefs: &StreamPrefs,
    identity: &ClientIdentity,
    pinned_fp: Option<[u8; 32]>,
    prepared_request_id: Option<&str>,
    timeout: Duration,
) -> Result<PlayerLaunchConfig> {
    negotiate_stream_launch_with_client_size(
        host,
        http_port,
        https_port,
        app_id,
        app_title,
        prefs,
        None,
        identity,
        pinned_fp,
        prepared_request_id,
        timeout,
    )
}

/// Same as [`negotiate_stream_launch`], accepting an optional live client display size `(w, h)`
/// so `ResolutionMode::MatchClient` dynamically resolves the current screen resolution at
/// connect time and uses the exact same dimensions for both the Host request and local player.
#[allow(clippy::too_many_arguments)]
pub fn negotiate_stream_launch_with_client_size(
    host: &str,
    http_port: u16,
    https_port: u16,
    app_id: u32,
    app_title: &str,
    prefs: &StreamPrefs,
    live_client_size: Option<(u32, u32)>,
    identity: &ClientIdentity,
    pinned_fp: Option<[u8; 32]>,
    prepared_request_id: Option<&str>,
    timeout: Duration,
) -> Result<PlayerLaunchConfig> {
    negotiate_stream_launch_with_takeover(host, http_port, https_port, app_id, app_title,
        prefs, live_client_size, identity, pinned_fp, prepared_request_id, timeout, false)
}

/// Only callers with explicit consent to replace an active session set this flag.
#[allow(clippy::too_many_arguments)]
pub fn negotiate_stream_launch_with_takeover(
    host: &str,
    http_port: u16,
    https_port: u16,
    app_id: u32,
    app_title: &str,
    prefs: &StreamPrefs,
    live_client_size: Option<(u32, u32)>,
    identity: &ClientIdentity,
    pinned_fp: Option<[u8; 32]>,
    prepared_request_id: Option<&str>,
    timeout: Duration,
    replace_session: bool,
) -> Result<PlayerLaunchConfig> {
    let info = fetch_server_info(host, http_port, timeout).ok();
    let resume = info.as_ref().is_some_and(|s| s.current_game == app_id);
    let verb = if resume { "resume" } else { "launch" };

    let mut ri_key = Zeroizing::new([0u8; 16]);
    let mut key_id_bytes = [0u8; 4];
    OsRng.fill_bytes(ri_key.as_mut());
    OsRng.fill_bytes(&mut key_id_bytes);
    let ri_key_id = i32::from_be_bytes(key_id_bytes) & 0x7FFF_FFFF;
    let key_hex: String = ri_key.iter().map(|b| format!("{b:02x}")).collect();

    let (channels, mask): (u8, u32) = match prefs.audio_config {
        piulink_client_app::AudioConfigPref::Stereo => (2, 0x3),
        piulink_client_app::AudioConfigPref::Surround51 => (6, 0x3F),
        piulink_client_app::AudioConfigPref::Surround71 => (8, 0x63F),
    };
    let surround = (mask << 16) | u32::from(channels);
    let (effective_width, effective_height) =
        resolve_effective_stream_resolution(prefs, live_client_size);
    let req_uuid = uuid::Uuid::new_v4().simple().to_string();

    let mut path = build_launch_request_path_with_options(
        verb,
        &req_uuid,
        app_id,
        effective_width,
        effective_height,
        prefs.fps,
        &key_hex,
        ri_key_id,
        prefs.hdr_enabled,
        surround,
        prefs.optimize_game_settings,
        prefs.play_audio_on_host,
        prepared_request_id,
    );

    if replace_session {
        path.push_str("&replacesession=1");
    }
    let body = https_get_mtls(host, https_port, &path, identity, pinned_fp, timeout)?;

    let doc = Document::parse(&body)
        .map_err(|e| anyhow::anyhow!("parse launch/resume XML: {e}"))?;
    let root = doc.root_element();
    if let Some(code) = root.attribute("status_code") {
        if code != "200" {
            let msg = root.attribute("status_message").unwrap_or("launch failed");
            bail!("Host rejected {verb} ({code}): {msg}");
        }
    }
    let rtsp_url = child_text(root, "sessionUrl0")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("rtsp://{host}:48010"));

    let codec = match prefs.codec {
        piulink_client_app::VideoCodecPref::H264 => "h264",
        piulink_client_app::VideoCodecPref::Hevc => "hevc",
        piulink_client_app::VideoCodecPref::Av1 => "av1",
        piulink_client_app::VideoCodecPref::Auto => "auto",
    }
    .to_string();

    let resolution_mode = match prefs.resolution_mode {
        ResolutionMode::Fixed => "fixed",
        ResolutionMode::MatchHost => "match_host",
        ResolutionMode::MatchClient => "match_client",
    }
    .to_string();
    let frame_pacing = match prefs.frame_pacing {
        piulink_client_app::FramePacingPref::Balanced => "balanced",
        piulink_client_app::FramePacingPref::LowestLatency => "lowest_latency",
        piulink_client_app::FramePacingPref::SmoothestVideo => "smoothest_video",
    }
    .to_string();

    Ok(PlayerLaunchConfig {
        endpoint: format!("{host}:{http_port}"),
        peer_address: host.to_string(),
        rtsp_url,
        ri_key: *ri_key,
        ri_key_id,
        width: effective_width,
        height: effective_height,
        resolution_mode,
        fps: prefs.fps as u16,
        codec,
        server_codec_modes: info.as_ref().and_then(|s| s.server_codec_modes),
        bitrate_kbps: prefs.bitrate_kbps,
        audio_channels: channels,
        frame_pacing,
        play_audio_on_host: prefs.play_audio_on_host,
        optimize_game_settings: prefs.optimize_game_settings,
        stretch_video: prefs.stretch_video,
        preferred_display_id: prefs.preferred_display_id.clone(),
        smart_super_screen: true,
        privacy_screen: false,
        lock_on_disconnect: false,
        capture_system_keys: true,
        display_mode: "windowed".to_string(),
        desktop_mouse_mode: true,
        app_version: info.as_ref().and_then(|s| s.app_version.clone()),
        hdr: prefs.hdr_enabled,
        color_range: "auto".to_string(),
        show_performance_overlay: false,
        title: format!("PiuLink — {app_title} ({host})"),
        key_map: None,
        cursor_scale_percent: 100,
    })
}

/// Sends `/cancel` to quit the currently running Host application.
pub fn quit_remote_app(
    host: &str,
    _http_port: u16,
    https_port: u16,
    identity: &ClientIdentity,
    pinned_fp: Option<[u8; 32]>,
    timeout: Duration,
) -> Result<()> {
    let path = format!(
        "/cancel?uniqueid={CLIENT_UNIQUE_ID}&uuid={}",
        uuid::Uuid::new_v4().simple()
    );
    let body = https_get_mtls(host, https_port, &path, identity, pinned_fp, timeout)?;
    let doc = Document::parse(&body).map_err(|e| anyhow::anyhow!("parse /cancel XML: {e}"))?;
    let root = doc.root_element();
    if let Some(code) = root.attribute("status_code") {
        if code != "200" {
            let msg = root.attribute("status_message").unwrap_or("cancel failed");
            bail!("Host rejected quit ({code}): {msg}");
        }
    }
    Ok(())
}

/// Parses an address string into `(host, http_port)` using `piulink_client_core::Endpoint`.
pub fn parse_endpoint_host_port(address: &str) -> Result<(String, u16)> {
    let ep = Endpoint::parse(address).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok((ep.host, ep.port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_client_uses_live_screen_size_instead_of_stale_saved_dimensions() {
        let prefs = StreamPrefs {
            width: 1920,
            height: 1080,
            resolution_mode: ResolutionMode::MatchClient,
            fps: 60,
            ..StreamPrefs::default()
        };

        // Monitor / DPI scale changed to 2560x1600
        let (w1, h1) = resolve_effective_stream_resolution(&prefs, Some((2560, 1600)));
        assert_eq!((w1, h1), (2560, 1600));
        let path1 = build_launch_request_path(
            "launch",
            "req1",
            1,
            w1,
            h1,
            prefs.fps,
            "00",
            1,
            false,
            0x30002,
            None,
        );
        assert!(path1.contains("&mode=2560x1600x60&"));

        // Monitor / DPI scale changed again to odd 3441x1441 -> normalized to even 3440x1440
        let (w2, h2) = resolve_effective_stream_resolution(&prefs, Some((3441, 1441)));
        assert_eq!((w2, h2), (3440, 1440));
        let path2 = build_launch_request_path(
            "resume",
            "req2",
            1,
            w2,
            h2,
            prefs.fps,
            "00",
            1,
            false,
            0x30002,
            None,
        );
        assert!(path2.contains("&mode=3440x1440x60&"));
    }

    #[test]
    fn fixed_mode_ignores_live_client_size_and_keeps_configured_resolution() {
        let prefs = StreamPrefs {
            width: 1920,
            height: 1080,
            resolution_mode: ResolutionMode::Fixed,
            fps: 120,
            ..StreamPrefs::default()
        };
        assert_eq!(
            resolve_effective_stream_resolution(&prefs, Some((3840, 2160))),
            (1920, 1080)
        );
    }

    #[test]
    fn normalize_stream_dimension_clamps_and_rejects_too_small() {
        assert_eq!(normalize_stream_dimension(100, 100), None);
        assert_eq!(normalize_stream_dimension(9999, 5001), Some((7680, 5000)));
        assert_eq!(normalize_stream_dimension(1921, 1081), Some((1920, 1080)));
    }

    #[test]
    fn tls_pinning_rejects_missing_or_mismatched_pin_and_never_falls_back_to_plaintext() {
        use rustls::client::danger::ServerCertVerifier;
        use std::io::Read;
        use std::net::TcpListener;

        let dir = std::env::temp_dir().join(format!(
            "piulink-tls-pin-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let identity = ClientIdentity::load_or_create(&dir).unwrap();
        assert!(identity.rustls_config(None).is_err());
        assert!(identity.rustls_config(Some([0u8; 32])).is_err());

        // Verify FingerprintOrSelfSignedVerifier itself rejects None and mismatched certs
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let verifier = FingerprintOrSelfSignedVerifier {
            expected_sha256: None,
            algorithms: provider.signature_verification_algorithms,
        };
        let certs = certificates_from_pem(&identity.cert_pem).unwrap();
        let now = rustls::pki_types::UnixTime::now();
        let sn = ServerName::try_from("localhost".to_string()).unwrap();
        assert!(verifier
            .verify_server_cert(&certs[0], &[], &sn, &[], now)
            .is_err());

        let pinned_verifier = FingerprintOrSelfSignedVerifier {
            expected_sha256: Some([0xAA; 32]),
            algorithms: provider.signature_verification_algorithms,
        };
        assert!(pinned_verifier
            .verify_server_cert(&certs[0], &[], &sn, &[], now)
            .is_err());

        let actual_fp = cert_pem_fingerprint_bytes(std::str::from_utf8(&identity.cert_pem).unwrap()).unwrap();
        let ok_verifier = FingerprintOrSelfSignedVerifier {
            expected_sha256: Some(actual_fp),
            algorithms: provider.signature_verification_algorithms,
        };
        assert!(ok_verifier
            .verify_server_cert(&certs[0], &[], &sn, &[], now)
            .is_ok());

        // Verify fetch_app_list / quit_remote_app NEVER touch plaintext HTTP when TLS fails
        let plain_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let plain_port = plain_listener.local_addr().unwrap().port();
        let hit_plain = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let hit_clone = Arc::clone(&hit_plain);
        plain_listener.set_nonblocking(true).unwrap();

        let bogus_tls_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let tls_port = bogus_tls_listener.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            if let Ok((mut s, _)) = bogus_tls_listener.accept() {
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
            }
            if let Ok((mut s, _)) = plain_listener.accept() {
                hit_clone.store(true, std::sync::atomic::Ordering::Release);
                let mut buf = [0u8; 64];
                let _ = s.read(&mut buf);
            }
        });
        assert!(fetch_app_list(
            "127.0.0.1",
            plain_port,
            tls_port,
            &identity,
            Some(actual_fp),
            Duration::from_secs(2)
        )
        .is_err());
        let _ = t.join();
        assert!(
            !hit_plain.load(std::sync::atomic::Ordering::Acquire),
            "fetch_app_list must never fall back to plaintext HTTP"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
