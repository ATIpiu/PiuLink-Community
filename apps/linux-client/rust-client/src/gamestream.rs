//! Pure-Rust GameStream HTTP/HTTPS client using `piulink-client-core`.
//!
//! Handles `/serverinfo`, `/applist`, `/launch`, `/resume`, `/cancel` (quit),
//! client TLS identity generation & persistence, and negotiated stream launch params.

use anyhow::{bail, Context, Result};
use piulink_client_app::StreamPrefs;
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
        fs::write(&cert_path, &generated.cert_pem)?;
        fs::write(&key_path, generated.pkcs8_pem.as_slice())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600));
        }
        let fp = cert_fingerprint_hex(&generated.cert_pem)?;
        Ok(Self {
            cert_pem: generated.cert_pem,
            key_pem: generated.pkcs8_pem.to_vec(),
            fingerprint: fp,
        })
    }

    pub fn rustls_config(&self, pinned_host_sha256: Option<[u8; 32]>) -> Result<Arc<rustls::ClientConfig>> {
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
            expected_sha256: pinned_host_sha256,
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
        _now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        use subtle::ConstantTimeEq;
        if let Some(expected) = self.expected_sha256 {
            let cert_digest = Sha256::digest(end_entity.as_ref());
            let cert_match = bool::from(cert_digest.as_slice().ct_eq(&expected));
            let spki_match = x509_parser::parse_x509_certificate(end_entity.as_ref())
                .ok()
                .is_some_and(|(_, parsed)| {
                    let spki_digest = Sha256::digest(parsed.tbs_certificate.subject_pki.raw);
                    bool::from(spki_digest.as_slice().ct_eq(&expected))
                });
            if !cert_match && !spki_match {
                return Err(rustls::Error::InvalidCertificate(
                    rustls::CertificateError::UnknownIssuer,
                ));
            }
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

pub fn cert_pem_fingerprint_bytes(pem: &str) -> Option<[u8; 32]> {
    let certs = certificates_from_pem(pem.as_bytes()).ok()?;
    let der = certs.first()?;
    let digest = Sha256::digest(der.as_ref());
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

/// Fetches `/applist` over mTLS HTTPS (falling back to plain HTTP for local/test hosts if needed).
pub fn fetch_app_list(
    host: &str,
    http_port: u16,
    https_port: u16,
    identity: &ClientIdentity,
    pinned_fp: Option<[u8; 32]>,
    timeout: Duration,
) -> Result<Vec<RemoteApp>> {
    let path = format!(
        "/applist?uniqueid={CLIENT_UNIQUE_ID}&uuid={}",
        uuid::Uuid::new_v4().simple()
    );
    let body = match https_get_mtls(host, https_port, &path, identity, pinned_fp, timeout) {
        Ok(xml) => xml,
        Err(tls_err) => http_get_plain(host, http_port, &path, timeout).map_err(|_| tls_err)?,
    };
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
    let hdr_q = if prefs.hdr_enabled { "&hdrMode=1" } else { "" };
    let prepared_q = prepared_request_id
        .map(|id| format!("&piulinkPrepared={id}"))
        .unwrap_or_default();

    let path = format!(
        "/{verb}?uniqueid={CLIENT_UNIQUE_ID}&uuid={}&appid={app_id}&mode={}x{}x{}&additionalStates=1&sops=1&rikey={key_hex}&rikeyid={ri_key_id}{hdr_q}&localAudioPlayMode=0&continuousAudio=1&surroundAudioInfo={surround}&remoteControllersBitmap=1&gcmap=1&gcpersist=1&corever=1{prepared_q}",
        uuid::Uuid::new_v4().simple(),
        prefs.width,
        prefs.height,
        prefs.fps,
    );

    let body = match https_get_mtls(host, https_port, &path, identity, pinned_fp, timeout) {
        Ok(xml) => xml,
        Err(tls_err) => http_get_plain(host, http_port, &path, timeout).map_err(|_| tls_err)?,
    };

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

    Ok(PlayerLaunchConfig {
        endpoint: format!("{host}:{http_port}"),
        peer_address: host.to_string(),
        rtsp_url,
        ri_key: *ri_key,
        ri_key_id,
        width: prefs.width,
        height: prefs.height,
        fps: prefs.fps as u16,
        codec,
        server_codec_modes: info.as_ref().and_then(|s| s.server_codec_modes),
        bitrate_kbps: prefs.bitrate_kbps,
        audio_channels: channels,
        display_mode: "windowed".to_string(),
        desktop_mouse_mode: true,
        app_version: info.as_ref().and_then(|s| s.app_version.clone()),
        hdr: prefs.hdr_enabled,
        show_performance_overlay: false,
        title: format!("PiuLink — {app_title} ({host})"),
    })
}

/// Sends `/cancel` to quit the currently running Host application.
pub fn quit_remote_app(
    host: &str,
    http_port: u16,
    https_port: u16,
    identity: &ClientIdentity,
    pinned_fp: Option<[u8; 32]>,
    timeout: Duration,
) -> Result<()> {
    let path = format!(
        "/cancel?uniqueid={CLIENT_UNIQUE_ID}&uuid={}",
        uuid::Uuid::new_v4().simple()
    );
    let body = match https_get_mtls(host, https_port, &path, identity, pinned_fp, timeout) {
        Ok(xml) => xml,
        Err(tls_err) => http_get_plain(host, http_port, &path, timeout).map_err(|_| tls_err)?,
    };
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
    use rustls::client::danger::ServerCertVerifier;

    fn run_handshake(
        client_cfg: Arc<rustls::ClientConfig>,
        server_cfg: Arc<rustls::ServerConfig>,
    ) -> std::result::Result<(), rustls::Error> {
        let mut client = rustls::ClientConnection::new(
            client_cfg,
            ServerName::try_from("localhost").unwrap(),
        )?;
        let mut server = rustls::ServerConnection::new(server_cfg)?;
        let mut c2s = Vec::new();
        let mut s2c = Vec::new();
        for _ in 0..16 {
            c2s.clear();
            client.write_tls(&mut c2s).unwrap();
            if !c2s.is_empty() {
                server.read_tls(&mut c2s.as_slice()).unwrap();
                server.process_new_packets()?;
            }
            s2c.clear();
            server.write_tls(&mut s2c).unwrap();
            if !s2c.is_empty() {
                client.read_tls(&mut s2c.as_slice()).unwrap();
                client.process_new_packets()?;
            }
            if !client.is_handshaking() && !server.is_handshaking() {
                return Ok(());
            }
        }
        Ok(())
    }

    #[test]
    fn verifier_enforces_pin_and_real_tls_handshake_signatures() {
        let server_id = generate_client_identity(None, None).expect("generate server cert");
        let other_id = generate_client_identity(None, None).expect("generate other key");
        let client_gen = generate_client_identity(None, None).expect("generate client cert");

        let client_identity = ClientIdentity {
            cert_pem: client_gen.cert_pem,
            key_pem: client_gen.pkcs8_pem.to_vec(),
            fingerprint: "0".repeat(64),
        };

        let server_certs = certificates_from_pem(&server_id.cert_pem).expect("parse server cert");
        let server_cert = &server_certs[0];
        let mut expected_cert_fp = [0u8; 32];
        expected_cert_fp.copy_from_slice(&Sha256::digest(server_cert.as_ref()));

        // Verify both cert-DER SHA-256 and SPKI SHA-256 pins are accepted, and wrong pin rejected.
        let (_, parsed) = x509_parser::parse_x509_certificate(server_cert.as_ref()).unwrap();
        let mut expected_spki_fp = [0u8; 32];
        expected_spki_fp.copy_from_slice(&Sha256::digest(parsed.tbs_certificate.subject_pki.raw));

        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier_cert = FingerprintOrSelfSignedVerifier {
            expected_sha256: Some(expected_cert_fp),
            algorithms: provider.signature_verification_algorithms,
        };
        let verifier_spki = FingerprintOrSelfSignedVerifier {
            expected_sha256: Some(expected_spki_fp),
            algorithms: provider.signature_verification_algorithms,
        };
        let verifier_wrong = FingerprintOrSelfSignedVerifier {
            expected_sha256: Some([0xAA; 32]),
            algorithms: provider.signature_verification_algorithms,
        };
        let server_name = ServerName::try_from("localhost").unwrap();
        let now = rustls::pki_types::UnixTime::now();
        assert!(verifier_cert
            .verify_server_cert(server_cert, &[], &server_name, &[], now)
            .is_ok());
        assert!(verifier_spki
            .verify_server_cert(server_cert, &[], &server_name, &[], now)
            .is_ok());
        assert!(verifier_wrong
            .verify_server_cert(server_cert, &[], &server_name, &[], now)
            .is_err());

        // 1. Legitimate server (matching cert + private key) succeeds with matching pin.
        let server_key = rustls_pemfile::private_key(&mut std::io::Cursor::new(
            server_id.pkcs8_pem.as_slice(),
        ))
        .unwrap()
        .unwrap();
        let valid_server_cfg = Arc::new(
            rustls::ServerConfig::builder_with_provider(provider.clone())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(server_certs.clone(), server_key)
                .unwrap(),
        );
        let client_cfg = client_identity.rustls_config(Some(expected_cert_fp)).unwrap();
        assert!(run_handshake(client_cfg.clone(), valid_server_cfg.clone()).is_ok());

        // 2. Wrong pin fails the TLS handshake.
        let wrong_pin_client_cfg = client_identity.rustls_config(Some([0xBB; 32])).unwrap();
        assert!(run_handshake(wrong_pin_client_cfg, valid_server_cfg).is_err());

        // 3. MITM presenting the pinned server_cert but signing with a DIFFERENT private key must fail!
        let attacker_key = rustls_pemfile::private_key(&mut std::io::Cursor::new(
            other_id.pkcs8_pem.as_slice(),
        ))
        .unwrap()
        .unwrap();
        let attacker_signing_key = provider
            .key_provider
            .load_private_key(attacker_key)
            .unwrap();
        let forged_certified = Arc::new(rustls::sign::CertifiedKey::new(
            server_certs,
            attacker_signing_key,
        ));
        #[derive(Debug)]
        struct FixedResolver(Arc<rustls::sign::CertifiedKey>);
        impl rustls::server::ResolvesServerCert for FixedResolver {
            fn resolve(
                &self,
                _client_hello: rustls::server::ClientHello<'_>,
            ) -> Option<Arc<rustls::sign::CertifiedKey>> {
                Some(self.0.clone())
            }
        }
        let forged_server_cfg = Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_cert_resolver(Arc::new(FixedResolver(forged_certified))),
        );
        assert!(
            run_handshake(client_cfg, forged_server_cfg).is_err(),
            "MITM replaying pinned cert with mismatched private key must be rejected"
        );
    }
}
