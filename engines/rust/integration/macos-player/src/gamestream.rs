//! Pure-Rust GameStream HTTP/HTTPS client & device identity for macOS PiuLinkStream.
//! Zero OpenSSL — uses `rustls` + `ring` + `piulink-client-core`.

use crate::config::PlayerConfig;
use anyhow::{bail, Context, Result};
use base64::Engine;
use piulink_client_core::{
    certificates_from_pem, child_text, generate_client_identity, parse_server_info, Endpoint,
    GAMESTREAM_PORT,
};
use rand::{rngs::OsRng, RngCore};
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use roxmltree::Document;
use rustls::pki_types::ServerName;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use zeroize::Zeroizing;

const MAX_XML_BYTES: usize = 256 * 1024;
const CLIENT_UNIQUE_ID: &str = "0123456789ABCDEF";

#[derive(Debug, Clone)]
pub struct RemoteApp {
    pub id: u32,
    pub title: String,
}

#[derive(Debug, Clone)]
pub struct HostServerSummary {
    pub host: String,
    pub http_port: u16,
    pub https_port: u16,
    pub app_version: Option<String>,
    pub current_game: u32,
    pub server_codec_modes: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct ClientIdentity {
    pub cert_pem: Vec<u8>,
    pub key_pem: Vec<u8>,
    pub fingerprint: String,
}

pub fn identity_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    home.join("Library/Application Support/PiuLink/client-identity")
}

impl ClientIdentity {
    pub fn load_or_create() -> Result<Self> {
        let dir = identity_dir();
        let cert_path = dir.join("client.crt");
        let key_path = dir.join("client.key");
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
        fs::create_dir_all(&dir)?;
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

    pub fn rustls_config(&self) -> Result<Arc<rustls::ClientConfig>> {
        self.rustls_config_pinned(None)
    }

    pub fn rustls_config_pinned(
        &self,
        expected_host_pin: Option<&str>,
    ) -> Result<Arc<rustls::ClientConfig>> {
        let certs = certificates_from_pem(&self.cert_pem)
            .map_err(|_| anyhow::anyhow!("parse client cert PEM failed"))?;
        let mut key_reader = std::io::Cursor::new(&self.key_pem);
        let key = rustls_pemfile::private_key(&mut key_reader)
            .context("parse client private key PEM")?
            .ok_or_else(|| anyhow::anyhow!("no private key found in client.key"))?;

        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let builder = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .context("configure rustls protocol versions")?;

        let verifier: Arc<dyn rustls::client::danger::ServerCertVerifier> =
            match expected_host_pin.map(str::trim).filter(|s| !s.is_empty()) {
                Some(pin) => Arc::new(PinnedHostCertVerifier {
                    expected_sha256_upper: pin.to_ascii_uppercase(),
                }),
                None => Arc::new(SelfSignedHostVerifier),
            };

        let config = builder
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_auth_cert(certs, key)
            .context("configure mTLS")?;
        Ok(Arc::new(config))
    }
}

/// Sign device-access proof using a persistent P-256 key (fallback when PiuLinkDeviceSigner is absent).
pub fn sign_device_access_proof(host_pin: &str, nonce: &str, stream_pin: &str) -> Result<String> {
    let dir = identity_dir();
    fs::create_dir_all(&dir)?;
    let key_path = dir.join("device-access-p256.pk8");
    let rng = ring::rand::SystemRandom::new();
    let pkcs8_bytes = if key_path.is_file() {
        fs::read(&key_path)?
    } else {
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
            .map_err(|_| anyhow::anyhow!("failed to generate P-256 key"))?;
        fs::write(&key_path, doc.as_ref())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600));
        }
        doc.as_ref().to_vec()
    };
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &pkcs8_bytes, &rng)
        .map_err(|_| anyhow::anyhow!("failed to load P-256 key"))?;
    let transcript = format!("piulink-device-access-v1\n{host_pin}\n{nonce}\n{stream_pin}");
    let sig = pair
        .sign(&rng, transcript.as_bytes())
        .map_err(|_| anyhow::anyhow!("failed to sign transcript"))?;
    // Wrap raw uncompressed P-256 public point (65 bytes) in standard X.509 SubjectPublicKeyInfo DER header (26 bytes)
    const P256_SPKI_PREFIX: [u8; 26] = [
        0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08,
        0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
    ];
    let mut spki = Vec::with_capacity(P256_SPKI_PREFIX.len() + pair.public_key().as_ref().len());
    spki.extend_from_slice(&P256_SPKI_PREFIX);
    spki.extend_from_slice(pair.public_key().as_ref());
    let b64 = base64::engine::general_purpose::STANDARD;
    let json = serde_json::json!({
        "key": b64.encode(&spki),
        "signature": b64.encode(sig.as_ref()),
    });
    Ok(json.to_string())
}

#[derive(Debug)]
struct PinnedHostCertVerifier {
    expected_sha256_upper: String,
}

impl rustls::client::danger::ServerCertVerifier for PinnedHostCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        // Hosts advertise the SHA-256 of the certificate's SPKI (not the whole
        // certificate DER), matching the Android/Windows/Linux pin verifiers.
        let Ok((rest, parsed)) = x509_parser::parse_x509_certificate(end_entity.as_ref()) else {
            return Err(rustls::Error::General(
                "host certificate could not be parsed".into(),
            ));
        };
        if !rest.is_empty() {
            return Err(rustls::Error::General(
                "host certificate has trailing data".into(),
            ));
        }
        let digest = Sha256::digest(parsed.public_key().raw);
        let mut actual = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut actual, "{b:02X}");
        }
        let a = actual.as_bytes();
        let b = self.expected_sha256_upper.as_bytes();
        let mut diff = a.len() ^ b.len();
        for i in 0..a.len().max(b.len()) {
            diff |= usize::from(*a.get(i).unwrap_or(&0) ^ *b.get(i).unwrap_or(&0));
        }
        if diff == 0 {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "host public key SHA-256 fingerprint mismatch".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        #[allow(deprecated)]
        let algs = &rustls::crypto::ring::default_provider().signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, cert, dss, algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        #[allow(deprecated)]
        let algs = &rustls::crypto::ring::default_provider().signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, cert, dss, algs)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        #[allow(deprecated)]
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[derive(Debug)]
struct SelfSignedHostVerifier;

impl rustls::client::danger::ServerCertVerifier for SelfSignedHostVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        #[allow(deprecated)]
        let algs = &rustls::crypto::ring::default_provider().signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, cert, dss, algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        #[allow(deprecated)]
        let algs = &rustls::crypto::ring::default_provider().signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, cert, dss, algs)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        #[allow(deprecated)]
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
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

fn connect_with_timeout(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    let addrs: Vec<_> = (host, port)
        .to_socket_addrs()
        .with_context(|| format!("resolve {host}:{port}"))?
        .collect();
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(s) => return Ok(s),
            Err(e) => last_err = Some(e),
        }
    }
    Err(anyhow::anyhow!(
        "connect {host}:{port} failed: {}",
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "no addresses".into())
    ))
}

fn http_get_raw<S: Read + Write>(stream: &mut S, host_header: &str, path: &str) -> Result<String> {
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\nUser-Agent: PiuLink-Mac/0.2\r\n\r\n"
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
        .ok_or_else(|| anyhow::anyhow!("malformed HTTP response"))?;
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
        decode_chunked(body_bytes)
    } else {
        body_bytes.to_vec()
    };
    Ok(String::from_utf8_lossy(&decoded).to_string())
}

fn decode_chunked(mut input: &[u8]) -> Vec<u8> {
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
    out
}

fn http_get_plain(host: &str, port: u16, path: &str, timeout: Duration) -> Result<String> {
    let mut stream = connect_with_timeout(host, port, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    http_get_raw(&mut stream, &format!("{host}:{port}"), path)
}

fn https_get_mtls(
    host: &str,
    https_port: u16,
    path: &str,
    identity: &ClientIdentity,
    timeout: Duration,
) -> Result<String> {
    let tcp = connect_with_timeout(host, https_port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;

    let cfg = identity.rustls_config()?;
    let server_name = ServerName::try_from(host.to_string())
        .or_else(|_| ServerName::try_from("localhost".to_string()))
        .map_err(|e| anyhow::anyhow!("invalid TLS server name: {e}"))?;
    let conn = rustls::ClientConnection::new(cfg, server_name)
        .context("initialize rustls ClientConnection")?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);
    http_get_raw(&mut tls, &format!("{host}:{https_port}"), path)
}

pub fn parse_target(target: &str) -> Result<(String, u16)> {
    let ep = Endpoint::parse(target).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok((ep.host, ep.port))
}

pub fn fetch_server_info(host: &str, http_port: u16, timeout: Duration) -> Result<HostServerSummary> {
    let port = if http_port == 0 {
        GAMESTREAM_PORT
    } else {
        http_port
    };
    let body = http_get_plain(host, port, "/serverinfo", timeout)?;
    let parsed =
        parse_server_info(&body).map_err(|e| anyhow::anyhow!("parse /serverinfo XML: {e}"))?;
    let https_port = parsed.https_port.unwrap_or_else(|| port.saturating_sub(5));
    Ok(HostServerSummary {
        host: host.to_string(),
        http_port: port,
        https_port,
        app_version: (!parsed.app_version.is_empty()).then_some(parsed.app_version),
        current_game: parsed.current_game,
        server_codec_modes: (parsed.server_codec_mode_support != 0)
            .then_some(parsed.server_codec_mode_support),
    })
}

pub fn fetch_app_list(target: &str, timeout: Duration) -> Result<Vec<RemoteApp>> {
    let (host, http_port) = parse_target(target)?;
    let https_port = fetch_server_info(&host, http_port, timeout)
        .map(|s| s.https_port)
        .unwrap_or_else(|_| http_port.saturating_sub(5));
    let identity = ClientIdentity::load_or_create()?;
    let path = format!(
        "/applist?uniqueid={CLIENT_UNIQUE_ID}&uuid={}",
        uuid::Uuid::new_v4().simple()
    );
    let body = https_get_mtls(&host, https_port, &path, &identity, timeout)?;
    parse_app_list_xml(&body)
}

fn parse_app_list_xml(xml: &str) -> Result<Vec<RemoteApp>> {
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
        apps.push(RemoteApp { id, title });
    }
    Ok(apps)
}

pub fn quit_remote_app(target: &str, timeout: Duration) -> Result<()> {
    let (host, http_port) = parse_target(target)?;
    let https_port = fetch_server_info(&host, http_port, timeout)
        .map(|s| s.https_port)
        .unwrap_or_else(|_| http_port.saturating_sub(5));
    let identity = ClientIdentity::load_or_create()?;
    let path = format!(
        "/cancel?uniqueid={CLIENT_UNIQUE_ID}&uuid={}",
        uuid::Uuid::new_v4().simple()
    );
    let body = https_get_mtls(&host, https_port, &path, &identity, timeout)?;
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

/// Negotiate `/serverinfo` + `/applist` + `/launch` (or `/resume`) and populate
/// `cfg` with `rtsp_url`, `ri_key`, `ri_key_id`, `app_version`, `server_codec_modes`.
pub fn negotiate_stream_session(cfg: &mut PlayerConfig, timeout: Duration) -> Result<()> {
    let (host, http_port) = parse_target(&cfg.endpoint)?;
    let info = fetch_server_info(&host, http_port, timeout).ok();
    let https_port = info
        .as_ref()
        .map(|s| s.https_port)
        .unwrap_or_else(|| http_port.saturating_sub(5));
    let identity = ClientIdentity::load_or_create()?;

    let wanted_app = cfg.app_name.as_deref().unwrap_or("Desktop").trim();
    let app_id = if let Ok(parsed_id) = wanted_app.parse::<u32>() {
        parsed_id
    } else {
        let apps = fetch_app_list(&cfg.endpoint, timeout).unwrap_or_default();
        apps.iter()
            .find(|a| a.title.eq_ignore_ascii_case(wanted_app))
            .or_else(|| apps.first())
            .map(|a| a.id)
            .unwrap_or(1)
    };

    let resume = info.as_ref().is_some_and(|s| s.current_game == app_id);
    let verb = if resume { "resume" } else { "launch" };

    let mut ri_key = Zeroizing::new([0u8; 16]);
    let mut key_id_bytes = [0u8; 4];
    OsRng.fill_bytes(ri_key.as_mut());
    OsRng.fill_bytes(&mut key_id_bytes);
    let ri_key_id = (i32::from_be_bytes(key_id_bytes) & 0x7FFF_FFFF) as u32;
    let key_hex: String = ri_key.iter().map(|b| format!("{b:02x}")).collect();

    let (channels, mask): (u8, u32) = match cfg.audio_channels {
        6 => (6, 0x3F),
        8 => (8, 0x63F),
        _ => (2, 0x03),
    };
    let surround = (mask << 16) | u32::from(channels);
    let hdr_q = if cfg.hdr { "&hdrMode=1" } else { "" };
    let local_audio = if cfg.audio_on_host { 1 } else { 0 };
    let lease_q = match std::env::var("PIULINK_DISPLAY_LEASE")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        Some(id) => {
            cfg.session_id = Some(id.clone());
            println!("PIULINK_SESSION_ID={id}");
            format!("&piulinkprepared={id}")
        }
        None => {
            let companion_port = 48011u16;
            let permit = std::env::var("PIULINK_LAUNCH_PERMIT")
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    authorize_device_access(&host, companion_port, None, false, timeout)
                        .ok()
                        .and_then(|v| {
                            if v.get("status").and_then(|s| s.as_str()) == Some("Authorized") {
                                v.get("launchPermit")
                                    .and_then(|p| p.as_str())
                                    .map(ToOwned::to_owned)
                            } else {
                                None
                            }
                        })
                });
            if let Some(permit) = permit {
                let req_disp = std::env::var("PIULINK_DISPLAY_ID")
                    .ok()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                let scale_percent = std::env::var("PIULINK_DISPLAY_SCALE")
                    .ok()
                    .and_then(|s| s.trim().parse::<u32>().ok())
                    .unwrap_or(0);
                let gather_windows = std::env::var("PIULINK_GATHER_WINDOWS")
                    .ok()
                    .is_some_and(|s| matches!(s.trim(), "1" | "true" | "TRUE"));
                match prepare_companion_display(
                    &host,
                    companion_port,
                    req_disp.as_deref(),
                    cfg.width,
                    cfg.height,
                    u32::from(cfg.fps),
                    scale_percent,
                    gather_windows,
                    &permit,
                    &identity,
                    timeout,
                ) {
                    Ok(prepared_id) => {
                        cfg.session_id = Some(prepared_id.clone());
                        println!("PIULINK_SESSION_ID={prepared_id}");
                        format!("&piulinkprepared={prepared_id}")
                    }
                    Err(err) => {
                        eprintln!("PiuLinkStream: companion display prepare failed: {err}");
                        String::new()
                    }
                }
            } else {
                String::new()
            }
        }
    };

    let sops = if cfg.game_optimization { 1 } else { 0 };
    let path = format!(
        "/{verb}?uniqueid={CLIENT_UNIQUE_ID}&uuid={}&appid={app_id}&mode={}x{}x{}&additionalStates=1&sops={sops}&rikey={key_hex}&rikeyid={ri_key_id}{hdr_q}&localAudioPlayMode={local_audio}&continuousAudio=1&surroundAudioInfo={surround}&remoteControllersBitmap=1&gcmap=1&gcpersist=1&corever=1{lease_q}",
        uuid::Uuid::new_v4().simple(),
        cfg.width,
        cfg.height,
        cfg.fps,
    );

    let body = https_get_mtls(&host, https_port, &path, &identity, timeout)?;

    let doc = Document::parse(&body)
        .map_err(|e| anyhow::anyhow!("parse {verb} XML: {e}"))?;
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

    cfg.peer_address = Some(host);
    cfg.rtsp_url = Some(rtsp_url);
    cfg.ri_key = *ri_key;
    cfg.ri_key_id = ri_key_id;
    if let Some(s) = info {
        if let Some(ver) = s.app_version {
            cfg.app_version = Some(ver);
        }
        if s.server_codec_modes.is_some() {
            cfg.server_codec_modes = s.server_codec_modes;
        }
    }
    Ok(())
}

fn read_access_frame(stream: &mut impl Read) -> Result<serde_json::Value> {
    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf).context("read access frame length")?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > 16384 {
        bail!("invalid access frame length: {len}");
    }
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).context("read access frame body")?;
    serde_json::from_slice(&body).context("parse access frame JSON")
}

fn write_access_frame(stream: &mut impl Write, val: &serde_json::Value) -> Result<()> {
    let bytes = serde_json::to_vec(val)?;
    let len = u32::try_from(bytes.len()).context("access frame too large")?;
    stream.write_all(&len.to_be_bytes())?;
    stream.write_all(&bytes)?;
    stream.flush()?;
    Ok(())
}

fn read_companion_host_pin(host: &str, companion_port: u16, timeout: Duration) -> Result<String> {
    let mut tcp = connect_with_timeout(host, companion_port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    tcp.write_all(&[0x02])?;
    tcp.flush()?;
    let mut buf = [0u8; 64];
    tcp.read_exact(&mut buf).context("read companion host fingerprint")?;
    let fp = String::from_utf8(buf.to_vec()).context("companion fingerprint not UTF-8")?;
    if fp.len() != 64 || !fp.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("invalid companion host fingerprint");
    }
    Ok(fp.to_ascii_uppercase())
}

fn local_machine_name() -> String {
    std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Mac 客户端".to_owned())
}

pub fn authorize_device_access(
    host: &str,
    companion_port: u16,
    password: Option<&str>,
    request_approval: bool,
    timeout: Duration,
) -> Result<serde_json::Value> {
    let host_pin = read_companion_host_pin(host, companion_port, timeout)?;
    let identity = ClientIdentity::load_or_create()?;
    let tls_cfg = identity.rustls_config_pinned(Some(&host_pin))?;

    let mut tcp = connect_with_timeout(host, companion_port, timeout)?;
    let wait_timeout = if request_approval {
        Duration::from_secs(65)
    } else {
        timeout
    };
    tcp.set_read_timeout(Some(wait_timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    tcp.write_all(&[0x01])?;
    tcp.flush()?;

    let server_name = ServerName::try_from("localhost".to_owned())
        .map_err(|e| anyhow::anyhow!("invalid server name: {e}"))?;
    let conn = rustls::ClientConnection::new(tls_cfg, server_name)?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);

    let challenge = read_access_frame(&mut tls)?;
    let nonce = challenge
        .get("nonce")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("host returned empty device access nonce"))?;

    let proof_json_str = sign_device_access_proof(&host_pin, nonce, &identity.fingerprint)?;
    let proof_pair: serde_json::Value = serde_json::from_str(&proof_json_str)?;
    let key_b64 = proof_pair["key"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("missing signed key"))?;
    let sig_b64 = proof_pair["signature"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("missing signature"))?;

    let mut payload = serde_json::json!({
        "key": key_b64,
        "signature": sig_b64,
        "name": local_machine_name(),
        "requestApproval": request_approval,
        "directAddress": true,
    });
    if let Some(pwd) = password.filter(|p| !p.is_empty()) {
        payload["password"] = serde_json::Value::String(pwd.to_owned());
    }
    write_access_frame(&mut tls, &payload)?;

    let mut reply = read_access_frame(&mut tls)?;
    if let Some(obj) = reply.as_object_mut() {
        obj.insert(
            "hostFingerprint".to_owned(),
            serde_json::Value::String(host_pin),
        );
    }
    Ok(reply)
}

fn build_display_select_payload(
    request_id: &str,
    display_id: Option<&str>,
    scale_percent: u32,
    gather_windows: bool,
    access_permit: &str,
) -> serde_json::Value {
    // Non-exclusive display selection must not carry width/height/fps: Windows Host
    // rejects that combination with 400 invalid_resolution, which leaves the launch
    // gate unarmed.
    let mut payload = serde_json::json!({
        "requestId": request_id,
        "exclusive": false,
    });
    if let Some(disp) = display_id.map(str::trim).filter(|s| !s.is_empty()) {
        payload["deviceId"] = serde_json::Value::String(disp.to_owned());
        if gather_windows {
            payload["gatherWindows"] = serde_json::json!(true);
        }
        if scale_percent > 0 {
            payload["scalePercent"] = serde_json::json!(scale_percent);
        }
    }
    if !access_permit.is_empty() {
        payload["accessPermit"] = serde_json::Value::String(access_permit.to_owned());
    }
    payload
}

fn pick_display_id_from_inventory(
    inventory: &serde_json::Value,
    preferred: Option<&str>,
) -> Option<String> {
    let items = inventory
        .get("displays")
        .or_else(|| inventory.get("outputs"))
        .or_else(|| inventory.as_array().map(|_| inventory))
        .and_then(|value| value.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let field_str = |item: &serde_json::Value| {
        item.get("deviceId")
            .or_else(|| item.get("id"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    };
    let flag = |item: &serde_json::Value, names: &[&str]| {
        names
            .iter()
            .any(|name| item.get(*name).and_then(serde_json::Value::as_bool) == Some(true))
    };
    if let Some(id) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        let present = items
            .iter()
            .any(|item| field_str(item).is_some_and(|d| d.eq_ignore_ascii_case(id)));
        if items.is_empty() || present {
            return Some(id.to_owned());
        }
    }
    let find = |pred: &dyn Fn(&serde_json::Value) -> bool| {
        items.iter().find(|item| pred(item)).and_then(|item| field_str(item))
    };
    let physical = |item: &serde_json::Value| !flag(item, &["isVirtual", "virtual"]);
    find(&|item| flag(item, &["isSelected", "selected"]) && physical(item))
        .or_else(|| find(&|item| flag(item, &["isPrimary", "primary"]) && physical(item)))
        .or_else(|| find(&physical))
        .or_else(|| items.iter().find_map(|item| field_str(item)))
}

fn companion_get_inventory(
    host: &str,
    companion_port: u16,
    identity: &ClientIdentity,
    timeout: Duration,
) -> Result<serde_json::Value> {
    let tls_cfg = identity.rustls_config()?;
    let tcp = connect_with_timeout(host, companion_port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    let server_name = ServerName::try_from("localhost".to_owned())
        .map_err(|e| anyhow::anyhow!("invalid server name: {e}"))?;
    let conn = rustls::ClientConnection::new(tls_cfg, server_name)?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);
    let req = format!(
        "GET /v1/displays HTTP/1.1\r\nHost: {host}:{companion_port}\r\nConnection: close\r\n\r\n"
    );
    tls.write_all(req.as_bytes())?;
    tls.flush()?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match tls.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len() + n > 256 * 1024 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(err) => return Err(err.into()),
        }
    }
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| anyhow::anyhow!("companion /v1/displays returned no headers"))?;
    let status_line = head.lines().next().unwrap_or("");
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if !(200..300).contains(&status_code) {
        bail!("companion /v1/displays failed ({status_code}): {status_line}");
    }
    Ok(serde_json::from_str(body).unwrap_or(serde_json::Value::Null))
}

fn resolve_companion_display_id(
    host: &str,
    companion_port: u16,
    identity: &ClientIdentity,
    timeout: Duration,
    preferred: Option<&str>,
) -> Option<String> {
    let inventory = companion_get_inventory(host, companion_port, identity, timeout)
        .unwrap_or(serde_json::Value::Null);
    pick_display_id_from_inventory(&inventory, preferred)
}

#[allow(clippy::too_many_arguments)]
pub fn prepare_companion_display(
    host: &str,
    companion_port: u16,
    display_id: Option<&str>,
    _width: u32,
    _height: u32,
    _fps: u32,
    scale_percent: u32,
    gather_windows: bool,
    access_permit: &str,
    identity: &ClientIdentity,
    timeout: Duration,
) -> Result<String> {
    let request_id = uuid::Uuid::new_v4().to_string();
    let resolved_display =
        resolve_companion_display_id(host, companion_port, identity, timeout, display_id);
    let body_val = build_display_select_payload(
        &request_id,
        resolved_display.as_deref(),
        scale_percent,
        gather_windows,
        access_permit,
    );
    let body = body_val.to_string();

    let tls_cfg = identity.rustls_config()?;
    let tcp = connect_with_timeout(host, companion_port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;

    let server_name = ServerName::try_from("localhost".to_owned())
        .map_err(|e| anyhow::anyhow!("invalid server name: {e}"))?;
    let conn = rustls::ClientConnection::new(tls_cfg, server_name)?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);

    let req = format!(
        "POST /v1/displays/select HTTP/1.1\r\nHost: {host}:{companion_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    tls.write_all(req.as_bytes())?;
    tls.flush()?;

    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match tls.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len() + n > 65536 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(err) => return Err(err.into()),
        }
    }
    let text = String::from_utf8_lossy(&raw);
    let status_line = text.lines().next().unwrap_or("");
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if !(200..300).contains(&status_code) {
        let body_part = text.split_once("\r\n\r\n").map(|(_, b)| b.trim()).unwrap_or("");
        bail!(
            "companion /v1/displays/select failed ({status_code}): {status_line} {body_part}"
        );
    }
    Ok(request_id)
}

#[cfg(test)]
mod pinned_verifier_tests {
    use super::*;
    use rustls::client::danger::ServerCertVerifier;
    use rustls::pki_types::{CertificateDer, UnixTime};

    fn hex_upper(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            use std::fmt::Write;
            let _ = write!(&mut out, "{b:02X}");
        }
        out
    }

    fn test_certificate() -> (CertificateDer<'static>, String, String) {
        let identity = generate_client_identity(None, None).unwrap();
        let certs = certificates_from_pem(&identity.cert_pem).unwrap();
        let der = certs[0].clone();
        let (_, parsed) = x509_parser::parse_x509_certificate(der.as_ref()).unwrap();
        let spki_pin = hex_upper(&Sha256::digest(parsed.public_key().raw));
        let cert_pin = hex_upper(&Sha256::digest(der.as_ref()));
        (der, spki_pin, cert_pin)
    }

    #[test]
    fn pinned_verifier_accepts_host_spki_pin_and_rejects_cert_der_pin() {
        let (leaf, spki_pin, cert_pin) = test_certificate();
        assert_eq!(spki_pin.len(), 64);
        assert_ne!(spki_pin, cert_pin);
        let name = ServerName::try_from("localhost").unwrap();
        let now = UnixTime::since_unix_epoch(Duration::from_secs(1_797_786_498));

        let verifier = PinnedHostCertVerifier {
            expected_sha256_upper: spki_pin,
        };
        assert!(verifier
            .verify_server_cert(&leaf, &[], &name, &[], now)
            .is_ok());

        // Regression guard: hashing the whole certificate DER never matches the
        // SPKI fingerprint that Hosts advertise over marker 0x02.
        let legacy = PinnedHostCertVerifier {
            expected_sha256_upper: cert_pin,
        };
        assert!(legacy
            .verify_server_cert(&leaf, &[], &name, &[], now)
            .is_err());
    }

    #[test]
    fn pinned_verifier_rejects_wrong_pin_and_malformed_certificate() {
        let (leaf, spki_pin, _) = test_certificate();
        let name = ServerName::try_from("localhost").unwrap();
        let now = UnixTime::since_unix_epoch(Duration::from_secs(1_797_786_498));

        let wrong = PinnedHostCertVerifier {
            expected_sha256_upper: "0".repeat(64),
        };
        assert!(wrong
            .verify_server_cert(&leaf, &[], &name, &[], now)
            .is_err());

        let malformed = CertificateDer::from(vec![0u8; 16]);
        let verifier = PinnedHostCertVerifier {
            expected_sha256_upper: spki_pin,
        };
        assert!(verifier
            .verify_server_cert(&malformed, &[], &name, &[], now)
            .is_err());
    }
}

#[cfg(test)]
mod display_select_tests {
    use super::*;

    #[test]
    fn display_select_payload_matches_host_contract() {
        let payload = build_display_select_payload(
            "11111111-1111-4111-8111-111111111111",
            Some("phys-2"),
            125,
            true,
            "PERMIT",
        );
        assert_eq!(payload["requestId"], "11111111-1111-4111-8111-111111111111");
        assert_eq!(payload["exclusive"], false);
        assert_eq!(payload["deviceId"], "phys-2");
        assert_eq!(payload["gatherWindows"], true);
        assert_eq!(payload["scalePercent"], 125);
        assert_eq!(payload["accessPermit"], "PERMIT");
        // Windows Host rejects a non-exclusive request that also carries dimensions.
        assert!(payload.get("width").is_none());
        assert!(payload.get("height").is_none());
        assert!(payload.get("fps").is_none());

        let untargeted = build_display_select_payload("id", None, 125, true, "PERMIT");
        assert!(untargeted.get("deviceId").is_none());
        assert!(untargeted.get("gatherWindows").is_none());
        assert!(untargeted.get("scalePercent").is_none());
        assert_eq!(untargeted["accessPermit"], "PERMIT");
    }

    #[test]
    fn inventory_picker_prefers_selected_physical_display() {
        let inventory: serde_json::Value = serde_json::from_str(
            r#"{"displays":[
                {"deviceId":"vdd","isVirtual":true,"isSelected":true,"isPrimary":false},
                {"deviceId":"phys-2","isVirtual":false,"isSelected":false,"isPrimary":false},
                {"deviceId":"phys-1","isVirtual":false,"isSelected":false,"isPrimary":true}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            pick_display_id_from_inventory(&inventory, None).as_deref(),
            Some("phys-1")
        );
        assert_eq!(
            pick_display_id_from_inventory(&inventory, Some("phys-2")).as_deref(),
            Some("phys-2")
        );
        // A stale preferred ID not in the inventory falls back to the picker.
        assert_eq!(
            pick_display_id_from_inventory(&inventory, Some("gone")).as_deref(),
            Some("phys-1")
        );
        assert_eq!(
            pick_display_id_from_inventory(&serde_json::Value::Null, Some("phys-2")).as_deref(),
            Some("phys-2")
        );
    }
}
