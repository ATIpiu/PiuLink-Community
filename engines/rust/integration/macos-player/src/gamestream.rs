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

        let config = builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(SelfSignedHostVerifier))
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
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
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
    let body = match https_get_mtls(&host, https_port, &path, &identity, timeout) {
        Ok(xml) => xml,
        Err(tls_err) => http_get_plain(&host, http_port, &path, timeout).map_err(|_| tls_err)?,
    };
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
    let body = match https_get_mtls(&host, https_port, &path, &identity, timeout) {
        Ok(xml) => xml,
        Err(tls_err) => http_get_plain(&host, http_port, &path, timeout).map_err(|_| tls_err)?,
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
    let lease_q = std::env::var("PIULINK_DISPLAY_LEASE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|id| format!("&piulinkprepared={}", id.trim()))
        .unwrap_or_default();

    let path = format!(
        "/{verb}?uniqueid={CLIENT_UNIQUE_ID}&uuid={}&appid={app_id}&mode={}x{}x{}&additionalStates=1&sops=1&rikey={key_hex}&rikeyid={ri_key_id}{hdr_q}&localAudioPlayMode={local_audio}&continuousAudio=1&surroundAudioInfo={surround}&remoteControllersBitmap=1&gcmap=1&gcpersist=1&corever=1{lease_q}",
        uuid::Uuid::new_v4().simple(),
        cfg.width,
        cfg.height,
        cfg.fps,
    );

    let body = match https_get_mtls(&host, https_port, &path, &identity, timeout) {
        Ok(xml) => xml,
        Err(tls_err) => http_get_plain(&host, http_port, &path, timeout).map_err(|_| tls_err)?,
    };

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
