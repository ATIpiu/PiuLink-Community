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
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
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

fn ensure_private_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if !dir.exists() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .with_context(|| format!("create directory {}", dir.display()))?;
        }
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .with_context(|| format!("set 0700 permissions on {}", dir.display()))?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)
            .with_context(|| format!("create directory {}", dir.display()))?;
    }
    Ok(())
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let tmp_path = path.with_extension(format!("tmp.{}", std::process::id()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp_path)
            .with_context(|| format!("create temp file {}", tmp_path.display()))?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_path)
            .with_context(|| format!("create temp file {}", tmp_path.display()))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp_path, path)
        .with_context(|| format!("persist file {}", path.display()))?;
    Ok(())
}

fn normalize_sha256_pin(pin: &str) -> Result<String> {
    let trimmed = pin.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("host certificate fingerprint must be 64 hex characters");
    }
    Ok(trimmed.to_ascii_uppercase())
}

fn pinned_hosts_path() -> PathBuf {
    identity_dir()
        .parent()
        .map(|p| p.join("pinned_hosts.json"))
        .unwrap_or_else(|| identity_dir().join("pinned_hosts.json"))
}

fn load_pinned_hosts_from(path: &Path) -> Result<BTreeMap<String, String>> {
    if !path.is_file() {
        return Ok(BTreeMap::new());
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("read pinned hosts {}", path.display()))?;
    let parsed: BTreeMap<String, String> = serde_json::from_str(&raw)
        .with_context(|| format!("parse pinned hosts {}", path.display()))?;
    Ok(parsed)
}

fn is_loopback_host(host: &str) -> bool {
    let bare = host.trim().trim_matches(['[', ']']);
    if bare.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => v4.is_loopback(),
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
            }
        };
    }
    false
}

fn pinned_host_store_key(host: &str, host_id: Option<&str>) -> Option<String> {
    if let Some(id) = host_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            std::env::var("PIULINK_HOST_ID")
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        })
    {
        return Some(format!("id:{}", id.to_ascii_lowercase()));
    }
    if is_loopback_host(host) {
        // Ephemeral P2P loopback tunnels (127.x.y.z / ::1 / localhost) must never
        // collide in pinned_hosts.json under bare loopback IP.
        return None;
    }
    let bare = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
    (!bare.is_empty()).then_some(bare)
}

fn lookup_pinned_host_from(path: &Path, store_key: &str) -> Result<Option<String>> {
    let key = store_key.trim().to_ascii_lowercase();
    let map = load_pinned_hosts_from(path)?;
    match map.get(&key) {
        Some(pin) => Ok(Some(normalize_sha256_pin(pin)?)),
        None => Ok(None),
    }
}

fn verify_or_pin_host_at(
    path: &Path,
    store_key: Option<&str>,
    pin: &str,
    allow_new: bool,
) -> Result<String> {
    let normalized = normalize_sha256_pin(pin)?;
    let Some(key) = store_key.map(str::trim).filter(|s| !s.is_empty()) else {
        if !allow_new {
            bail!(
                "ephemeral loopback host has no logical host ID; pass --host-pin / PIULINK_HOST_PIN"
            );
        }
        return Ok(normalized);
    };
    let canon_key = key.to_ascii_lowercase();
    let mut map = load_pinned_hosts_from(path)?;
    if let Some(existing) = map.get(&canon_key) {
        let existing_norm = normalize_sha256_pin(existing)?;
        if existing_norm != normalized {
            bail!(
                "TLS certificate fingerprint mismatch for {canon_key} (pinned {existing_norm}, got {normalized}); possible MITM — re-pair explicitly if host identity rotated"
            );
        }
        return Ok(existing_norm);
    }
    if !allow_new {
        bail!(
            "host {canon_key} is not paired/pinned; authorize or pair first, or pass --host-pin / PIULINK_HOST_PIN"
        );
    }
    map.insert(canon_key, normalized.clone());
    let serialized = serde_json::to_vec_pretty(&map)?;
    write_private_file(path, &serialized)?;
    Ok(normalized)
}

fn resolve_host_pin_from(
    path: &Path,
    host: &str,
    store_key: Option<&str>,
    explicit_pin: Option<&str>,
) -> Result<String> {
    if let Some(raw) = explicit_pin.map(str::trim).filter(|s| !s.is_empty()) {
        let pin = normalize_sha256_pin(raw)?;
        if let Some(key) = store_key {
            if let Some(existing) = lookup_pinned_host_from(path, key)? {
                if existing != pin {
                    bail!(
                        "explicit --host-pin does not match pinned fingerprint for {host} (pinned {existing}, given {pin})"
                    );
                }
            }
        }
        return Ok(pin);
    }
    if let Ok(env_pin) = std::env::var("PIULINK_HOST_PIN") {
        let trimmed = env_pin.trim();
        if !trimmed.is_empty() {
            let pin = normalize_sha256_pin(trimmed)?;
            if let Some(key) = store_key {
                if let Some(existing) = lookup_pinned_host_from(path, key)? {
                    if existing != pin {
                        bail!(
                            "PIULINK_HOST_PIN does not match pinned fingerprint for {host} (pinned {existing}, env {pin})"
                        );
                    }
                }
            }
            return Ok(pin);
        }
    }
    if let Some(key) = store_key {
        if let Some(existing) = lookup_pinned_host_from(path, key)? {
            return Ok(existing);
        }
        // Fallback: migrate/read pin saved by apple-app in sibling device_pins.json.
        if let Some(raw_id) = key.strip_prefix("id:") {
            let legacy_path = path.with_file_name("device_pins.json");
            if let Some(existing) = lookup_pinned_host_from(&legacy_path, raw_id)? {
                return Ok(existing);
            }
        }
    }
    Err(anyhow::anyhow!(
        "no pinned TLS fingerprint for host {host}; re-authorize this host in PiuLink (one-tap) or pass --host-pin / PIULINK_HOST_PIN"
    ))
}

pub fn resolve_host_pin_for_target(host: &str, explicit_pin: Option<&str>) -> Result<String> {
    let store_key = pinned_host_store_key(host, None);
    resolve_host_pin_from(
        &pinned_hosts_path(),
        host,
        store_key.as_deref(),
        explicit_pin,
    )
}

pub fn pair_and_pin_host(target: &str, pin_arg: Option<&str>, timeout: Duration) -> Result<String> {
    let (host, _) = parse_target(target)?;
    let _ = ClientIdentity::load_or_create()?;
    let store_path = pinned_hosts_path();
    let store_key = pinned_host_store_key(&host, None);

    let explicit_hex = pin_arg
        .map(str::trim)
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|s| s.to_ascii_uppercase())
        .or_else(|| {
            std::env::var("PIULINK_HOST_PIN")
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        });

    if let Some(ref hex_pin) = explicit_hex {
        let normalized = normalize_sha256_pin(hex_pin)?;
        return verify_or_pin_host_at(&store_path, store_key.as_deref(), &normalized, true);
    }

    let trust_first_use = std::env::var("PIULINK_TRUST_FIRST_USE")
        .ok()
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE"));
    if !trust_first_use {
        bail!(
            "refusing unauthenticated pin lookup for {host}; pass explicit --pin <64-hex> / PIULINK_HOST_PIN or set PIULINK_TRUST_FIRST_USE=1"
        );
    }
    let companion_pin = read_companion_host_pin(&host, 48011, timeout)?;
    verify_or_pin_host_at(&store_path, store_key.as_deref(), &companion_pin, true)
}

pub fn identity_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("piulink-client"));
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
        ensure_private_dir(&dir)?;
        let generated = generate_client_identity(None, None)
            .map_err(|e| anyhow::anyhow!("generate client TLS identity: {e}"))?;
        write_private_file(&cert_path, &generated.cert_pem)?;
        write_private_file(&key_path, generated.pkcs8_pem.as_slice())?;
        let fp = cert_fingerprint_hex(&generated.cert_pem)?;
        Ok(Self {
            cert_pem: generated.cert_pem,
            key_pem: generated.pkcs8_pem.to_vec(),
            fingerprint: fp,
        })
    }

    pub fn rustls_config_pinned(
        &self,
        expected_host_pin: Option<&str>,
    ) -> Result<Arc<rustls::ClientConfig>> {
        let pin = expected_host_pin
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("refusing unpinned TLS connection without host SHA-256 fingerprint"))?;
        let normalized_pin = normalize_sha256_pin(pin)?;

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
            Arc::new(PinnedHostCertVerifier {
                expected_sha256_upper: normalized_pin,
            });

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
    ensure_private_dir(&dir)?;
    let key_path = dir.join("device-access-p256.pk8");
    let rng = ring::rand::SystemRandom::new();
    let pkcs8_bytes = if key_path.is_file() {
        fs::read(&key_path)?
    } else {
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
            .map_err(|_| anyhow::anyhow!("failed to generate P-256 key"))?;
        write_private_file(&key_path, doc.as_ref())?;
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
        now: rustls::pki_types::UnixTime,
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
        const CLOCK_SKEW_SECS: i64 = 300;
        let now_secs = i64::try_from(now.as_secs()).unwrap_or(i64::MAX);
        let not_before = parsed.validity().not_before.timestamp();
        let not_after = parsed.validity().not_after.timestamp();
        if now_secs.saturating_add(CLOCK_SKEW_SECS) < not_before {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::NotValidYet,
            ));
        }
        if now_secs.saturating_sub(CLOCK_SKEW_SECS) > not_after {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::Expired,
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

fn http_authority(host: &str, port: u16) -> String {
    Endpoint { host: host.to_owned(), port }.authority(port)
}

#[test]
fn direct_loopback_authority_brackets_ipv6_on_the_wire() {
    let (host, port) = parse_target("[::1]:48989").unwrap();
    assert_eq!(host, "::1");
    assert_eq!(http_authority(&host, port), "[::1]:48989");
    assert_eq!(http_authority(&host, 48011), "[::1]:48011");
    assert_eq!(http_authority("127.0.0.1", port), "127.0.0.1:48989");
    let server = std::net::TcpListener::bind("[::1]:0").unwrap();
    let selected = server.local_addr().unwrap().port();
    let worker = std::thread::spawn(move || {
        let (mut client, _) = server.accept().unwrap();
        client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut request = Vec::new();
        let mut ch = [0u8; 1];
        while !request.ends_with(b"\r\n\r\n") {
            client.read_exact(&mut ch).unwrap();
            request.push(ch[0]);
        }
        let request = String::from_utf8(request).unwrap();
        assert!(request.contains(&format!("Host: [::1]:{selected}\r\n")));
        client.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
    });
    assert_eq!(http_get_plain(&host, selected, "/serverinfo", Duration::from_secs(2)).unwrap(), "ok");
    worker.join().unwrap();
}

fn http_get_plain(host: &str, port: u16, path: &str, timeout: Duration) -> Result<String> {
    let mut stream = connect_with_timeout(host, port, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    http_get_raw(&mut stream, &http_authority(host, port), path)
}

fn https_get_mtls(
    host: &str,
    https_port: u16,
    path: &str,
    identity: &ClientIdentity,
    expected_host_pin: &str,
    timeout: Duration,
) -> Result<String> {
    let tcp = connect_with_timeout(host, https_port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;

    let cfg = identity.rustls_config_pinned(Some(expected_host_pin))?;
    let server_name = ServerName::try_from(host.to_string())
        .or_else(|_| ServerName::try_from("localhost".to_string()))
        .map_err(|e| anyhow::anyhow!("invalid TLS server name: {e}"))?;
    let conn = rustls::ClientConnection::new(cfg, server_name)
        .context("initialize rustls ClientConnection")?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);
    http_get_raw(&mut tls, &http_authority(host, https_port), path)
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
    let https_port = parsed.https_port.ok_or_else(|| {
        anyhow::anyhow!("/serverinfo from {host}:{port} did not advertise an HTTPS port")
    })?;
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
    fetch_app_list_with_pin(target, None, timeout)
}

pub fn fetch_app_list_with_pin(
    target: &str,
    explicit_pin: Option<&str>,
    timeout: Duration,
) -> Result<Vec<RemoteApp>> {
    let (host, http_port) = parse_target(target)?;
    let info = fetch_server_info(&host, http_port, timeout)
        .context("query host /serverinfo for HTTPS port")?;
    let store_key = pinned_host_store_key(&host, None);
    let host_pin = resolve_host_pin_from(
        &pinned_hosts_path(),
        &host,
        store_key.as_deref(),
        explicit_pin,
    )?;
    let identity = ClientIdentity::load_or_create()?;
    let path = format!(
        "/applist?uniqueid={CLIENT_UNIQUE_ID}&uuid={}",
        uuid::Uuid::new_v4().simple()
    );
    let body = https_get_mtls(&host, info.https_port, &path, &identity, &host_pin, timeout)?;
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
    quit_remote_app_with_pin(target, None, timeout)
}

pub fn quit_remote_app_with_pin(
    target: &str,
    explicit_pin: Option<&str>,
    timeout: Duration,
) -> Result<()> {
    let (host, http_port) = parse_target(target)?;
    let info = fetch_server_info(&host, http_port, timeout)
        .context("query host /serverinfo for HTTPS port")?;
    let store_key = pinned_host_store_key(&host, None);
    let host_pin = resolve_host_pin_from(
        &pinned_hosts_path(),
        &host,
        store_key.as_deref(),
        explicit_pin,
    )?;
    let identity = ClientIdentity::load_or_create()?;
    let path = format!(
        "/cancel?uniqueid={CLIENT_UNIQUE_ID}&uuid={}",
        uuid::Uuid::new_v4().simple()
    );
    let body = https_get_mtls(&host, info.https_port, &path, &identity, &host_pin, timeout)?;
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

fn gamepad_override(requested: &str, server_xml: &str) -> Option<String> {
    if !matches!(requested, "auto" | "x360" | "ds4" | "ds5") {
        return None;
    }
    let doc = Document::parse(server_xml).ok()?;
    let root = doc.root_element();
    let field = |name: &str| root.children().find(|n| n.has_tag_name(name))?.text();
    if root.attribute("status_code") != Some("200") || field("PairStatus") != Some("1") {
        return None;
    }
    field("PiuLinkGamepadModes")?.split(',').any(|mode| mode.trim() == requested)
        .then(|| format!("&gamepad={requested}"))
}

#[test]
fn gamepad_override_requires_advertised_and_paired_support() {
    let info = r#"<root status_code="200"><PairStatus>1</PairStatus><PiuLinkGamepadModes>auto,x360,ds4</PiuLinkGamepadModes></root>"#;
    assert_eq!(gamepad_override("ds4", info).as_deref(), Some("&gamepad=ds4"));
    assert_eq!(gamepad_override("auto", info).as_deref(), Some("&gamepad=auto"));
    for mode in ["ds5", "ds", "x360&appid=0", "none", "default"] {
        assert!(gamepad_override(mode, info).is_none());
    }
    assert!(gamepad_override("ds4", &info.replace(">1<", ">0<")).is_none());
    assert!(gamepad_override("ds4", &info.replace("200", "403")).is_none());
}

/// Negotiate `/serverinfo` + `/applist` + `/launch` (or `/resume`) and populate
/// `cfg` with `rtsp_url`, `ri_key`, `ri_key_id`, `app_version`, `server_codec_modes`.
pub fn negotiate_stream_session(cfg: &mut PlayerConfig, timeout: Duration) -> Result<()> {
    let (host, http_port) = parse_target(&cfg.endpoint)?;
    let info = match fetch_server_info(&host, http_port, timeout) {
        Ok(s) => Some(s),
        Err(err) => {
            if cfg.https_port.is_some() {
                None
            } else {
                return Err(err).context("query host /serverinfo before TLS stream negotiation");
            }
        }
    };
    let https_port = cfg
        .https_port
        .or_else(|| info.as_ref().map(|s| s.https_port))
        .ok_or_else(|| anyhow::anyhow!("missing HTTPS port from /serverinfo and --https-port"))?;
    let store_key = pinned_host_store_key(&host, None);
    let host_pin = resolve_host_pin_from(
        &pinned_hosts_path(),
        &host,
        store_key.as_deref(),
        cfg.host_pin.as_deref(),
    )?;
    let identity = ClientIdentity::load_or_create()?;

    // Do not trust the unencrypted discovery response for host input capabilities.
    let gamepad_q = std::env::var("PIULINK_HOST_GAMEPAD").ok()
        .filter(|mode| matches!(mode.as_str(), "auto" | "x360" | "ds4" | "ds5"))
        .and_then(|mode| {
            let path = format!("/serverinfo?uniqueid={CLIENT_UNIQUE_ID}&uuid={}", uuid::Uuid::new_v4().simple());
            let xml = https_get_mtls(&host, https_port, &path, &identity, &host_pin, timeout).ok()?;
            gamepad_override(&mode, &xml)
        }).unwrap_or_default();

    let wanted_app = cfg.app_name.as_deref().unwrap_or("Desktop").trim();
    let app_id = if let Ok(parsed_id) = wanted_app.parse::<u32>() {
        parsed_id
    } else {
        let applist_path = format!(
            "/applist?uniqueid={CLIENT_UNIQUE_ID}&uuid={}",
            uuid::Uuid::new_v4().simple()
        );
        let applist_xml = https_get_mtls(&host, https_port, &applist_path, &identity, &host_pin, timeout)?;
        let apps = parse_app_list_xml(&applist_xml).unwrap_or_default();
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
            let companion_port = std::env::var("PIULINK_COMPANION_PORT")
                .ok()
                .and_then(|s| s.trim().parse::<u16>().ok())
                .filter(|&p| p > 0)
                .unwrap_or(48011u16);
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
        "/{verb}?uniqueid={CLIENT_UNIQUE_ID}&uuid={}&appid={app_id}&mode={}x{}x{}&additionalStates=1&sops={sops}&rikey={key_hex}&rikeyid={ri_key_id}{hdr_q}&localAudioPlayMode={local_audio}&continuousAudio=1&surroundAudioInfo={surround}&remoteControllersBitmap=1&gcmap=1&gcpersist=1{gamepad_q}&corever=1{lease_q}",
        uuid::Uuid::new_v4().simple(),
        cfg.width,
        cfg.height,
        cfg.fps,
    );

    let body = https_get_mtls(&host, https_port, &path, &identity, &host_pin, timeout)?;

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
        .unwrap_or_else(|| format!("rtsp://{}", http_authority(&host, 48010)));

    cfg.peer_address = Some(host);
    cfg.host_pin = Some(host_pin);
    cfg.https_port = Some(https_port);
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
    authorize_device_access_with_pin(host, companion_port, password, request_approval, None, timeout)
}

fn resolve_authorize_pin_with_tofu(
    store_path: &Path,
    host: &str,
    host_id: Option<&str>,
    explicit_pin: Option<&str>,
    trust_first_use: bool,
    probe_pin: impl FnOnce() -> Result<String>,
) -> Result<(String, bool)> {
    let store_key = pinned_host_store_key(host, host_id);
    let has_explicit = explicit_pin.map(str::trim).is_some_and(|s| !s.is_empty())
        || std::env::var("PIULINK_HOST_PIN")
            .ok()
            .is_some_and(|s| !s.trim().is_empty());
    if has_explicit {
        // Explicit pin mismatch against a previously pinned host must fail closed
        // and never fall through to TOFU.
        let pinned = resolve_host_pin_from(store_path, host, store_key.as_deref(), explicit_pin)?;
        return Ok((pinned, false));
    }
    if let Some(ref key) = store_key {
        if let Some(existing) = lookup_pinned_host_from(store_path, key)? {
            return Ok((existing, false));
        }
    }
    if !trust_first_use {
        bail!(
            "host {host} is not paired/pinned; refusing unauthenticated companion 0x02 pin read without --host-pin / PIULINK_HOST_PIN or PIULINK_TRUST_FIRST_USE=1"
        );
    }
    let probed = probe_pin()?;
    if let Some(ref key) = store_key {
        if let Some(existing) = lookup_pinned_host_from(store_path, key)? {
            if existing != probed {
                bail!(
                    "Host certificate fingerprint mismatch for {host} (pinned {existing}, advertised {probed}); possible MITM"
                );
            }
        }
    }
    Ok((probed, true))
}

pub fn authorize_device_access_with_pin(
    host: &str,
    companion_port: u16,
    password: Option<&str>,
    request_approval: bool,
    explicit_pin: Option<&str>,
    timeout: Duration,
) -> Result<serde_json::Value> {
    let store_path = pinned_hosts_path();
    let trust_first_use = std::env::var("PIULINK_TRUST_FIRST_USE")
        .ok()
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE"));
    let store_key = pinned_host_store_key(host, None);
    let (host_pin, used_tofu) = resolve_authorize_pin_with_tofu(
        &store_path,
        host,
        None,
        explicit_pin,
        trust_first_use,
        || read_companion_host_pin(host, companion_port, timeout),
    )?;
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
    if used_tofu && reply.get("status").and_then(|s| s.as_str()) == Some("Authorized") {
        let _ = verify_or_pin_host_at(&store_path, store_key.as_deref(), &host_pin, true)?;
    }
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
    expected_host_pin: &str,
    timeout: Duration,
) -> Result<serde_json::Value> {
    let tls_cfg = identity.rustls_config_pinned(Some(expected_host_pin))?;
    let tcp = connect_with_timeout(host, companion_port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    let server_name = ServerName::try_from("localhost".to_owned())
        .map_err(|e| anyhow::anyhow!("invalid server name: {e}"))?;
    let conn = rustls::ClientConnection::new(tls_cfg, server_name)?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);
    let authority = http_authority(&host, companion_port);
    let req = format!(
        "GET /v1/displays HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n"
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
    expected_host_pin: &str,
    timeout: Duration,
    preferred: Option<&str>,
) -> Option<String> {
    let inventory = companion_get_inventory(
        host,
        companion_port,
        identity,
        expected_host_pin,
        timeout,
    )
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
    let store_key = pinned_host_store_key(host, None);
    let host_pin = resolve_host_pin_from(&pinned_hosts_path(), host, store_key.as_deref(), None)?;
    let request_id = uuid::Uuid::new_v4().to_string();
    let resolved_display = resolve_companion_display_id(
        host,
        companion_port,
        identity,
        &host_pin,
        timeout,
        display_id,
    );
    let body_val = build_display_select_payload(
        &request_id,
        resolved_display.as_deref(),
        scale_percent,
        gather_windows,
        access_permit,
    );
    let body = body_val.to_string();

    let tls_cfg = identity.rustls_config_pinned(Some(&host_pin))?;
    let tcp = connect_with_timeout(host, companion_port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;

    let server_name = ServerName::try_from("localhost".to_owned())
        .map_err(|e| anyhow::anyhow!("invalid server name: {e}"))?;
    let conn = rustls::ClientConnection::new(tls_cfg, server_name)?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);

    let authority = http_authority(&host, companion_port);
    let req = format!(
        "POST /v1/displays/select HTTP/1.1\r\nHost: {authority}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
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

pub fn build_display_tabs_from_companion_json(
    inventory: &serde_json::Value,
    session_resp: Option<&serde_json::Value>,
    override_active_id: Option<&str>,
    fallback_preferred_id: Option<&str>,
) -> Vec<crate::ipc::DisplayTabItem> {
    struct RawEntry {
        orig_pos: usize,
        capture_index: Option<u32>,
        device_id: String,
        session_key: String,
        name: String,
        width: u32,
        height: u32,
        is_primary: bool,
        is_virtual: bool,
        is_selected: bool,
    }

    let inv_root = inventory.get("inventory").unwrap_or(inventory);
    let inv_items = inv_root
        .get("displays")
        .or_else(|| inv_root.get("outputs"))
        .and_then(serde_json::Value::as_array)
        .or_else(|| inv_root.as_array())
        .cloned()
        .unwrap_or_default();

    let bool_any = |item: &serde_json::Value, keys: &[&str], default_val: bool| -> bool {
        for k in keys {
            if let Some(b) = item.get(*k).and_then(serde_json::Value::as_bool) {
                return b;
            }
        }
        default_val
    };
    let str_any = |item: &serde_json::Value, keys: &[&str]| -> String {
        for k in keys {
            if let Some(v) = item.get(*k) {
                if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    return s.to_owned();
                }
                if let Some(n) = v.as_u64() {
                    return n.to_string();
                }
            }
        }
        String::new()
    };

    let mut entries: Vec<RawEntry> = Vec::new();
    for (pos, item) in inv_items.iter().enumerate() {
        let active = bool_any(item, &["active"], true) && bool_any(item, &["captureAllowed"], true);
        if !active {
            continue;
        }
        let device_id = str_any(item, &["deviceId", "id", "key"]);
        let session_key = str_any(item, &["sessionOutputKey", "key"]);
        if device_id.is_empty() && session_key.is_empty() {
            continue;
        }
        let capture_index = item
            .get("captureIndex")
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| u32::try_from(n).ok());
        let name = str_any(item, &["name", "friendlyName", "windowsName"]);
        let width = item
            .get("width")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as u32;
        let height = item
            .get("height")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as u32;
        entries.push(RawEntry {
            orig_pos: pos,
            capture_index,
            device_id,
            session_key,
            name,
            width,
            height,
            is_primary: bool_any(item, &["isPrimary", "primary", "main"], false),
            is_virtual: bool_any(item, &["isVirtual", "virtual"], false),
            is_selected: bool_any(item, &["isSelected", "selected", "capture"], false),
        });
    }

    if let Some(sess_outputs) = session_resp
        .and_then(|v| v.get("outputs"))
        .and_then(serde_json::Value::as_array)
    {
        let any_sess_captured = sess_outputs
            .iter()
            .any(|o| bool_any(o, &["capture"], false) && bool_any(o, &["active"], true));
        if any_sess_captured {
            for e in &mut entries {
                e.is_selected = false;
            }
        }
        for (pos, out) in sess_outputs.iter().enumerate() {
            let active =
                bool_any(out, &["active"], true) && bool_any(out, &["captureAllowed"], true);
            if !active {
                continue;
            }
            let out_key = str_any(out, &["key", "id", "deviceId"]);
            if out_key.is_empty() {
                continue;
            }
            let out_capture = bool_any(out, &["capture"], false);
            if let Some(existing) = entries.iter_mut().find(|e| {
                (!e.session_key.is_empty() && e.session_key.eq_ignore_ascii_case(&out_key))
                    || (!e.device_id.is_empty() && e.device_id.eq_ignore_ascii_case(&out_key))
            }) {
                if existing.session_key.is_empty() {
                    existing.session_key = out_key;
                }
                if out_capture {
                    existing.is_selected = true;
                }
                if existing.name.is_empty() {
                    existing.name = str_any(out, &["name"]);
                }
            } else {
                let next_pos = entries.len() + pos;
                entries.push(RawEntry {
                    orig_pos: next_pos,
                    capture_index: None,
                    device_id: out_key.clone(),
                    session_key: out_key,
                    name: str_any(out, &["name"]),
                    width: 0,
                    height: 0,
                    is_primary: bool_any(out, &["isPrimary", "primary", "main"], false),
                    is_virtual: bool_any(out, &["isVirtual", "virtual"], false),
                    is_selected: out_capture,
                });
            }
        }
    }

    entries.sort_by_key(|e| (e.capture_index.unwrap_or(u32::MAX), e.orig_pos));

    if entries.is_empty() {
        return Vec::new();
    }

    let matches_id = |e: &RawEntry, target: &str| -> bool {
        let t = target.trim();
        !t.is_empty()
            && ((!e.device_id.is_empty() && e.device_id.eq_ignore_ascii_case(t))
                || (!e.session_key.is_empty() && e.session_key.eq_ignore_ascii_case(t)))
    };

    let active_idx = override_active_id
        .and_then(|id| entries.iter().position(|e| matches_id(e, id)))
        .or_else(|| entries.iter().position(|e| e.is_selected))
        .or_else(|| {
            fallback_preferred_id.and_then(|id| entries.iter().position(|e| matches_id(e, id)))
        })
        .or_else(|| entries.iter().position(|e| e.is_primary && !e.is_virtual))
        .or_else(|| entries.iter().position(|e| !e.is_virtual))
        .unwrap_or(0);

    entries
        .into_iter()
        .enumerate()
        .map(|(idx, e)| {
            let id = if !e.device_id.is_empty() {
                e.device_id
            } else {
                e.session_key
            };
            let title = crate::ipc::format_display_tab_title(
                idx,
                &e.name,
                e.width,
                e.height,
                e.is_virtual,
            );
            crate::ipc::DisplayTabItem {
                index: idx as u32,
                id,
                title,
                is_primary: e.is_primary,
                current: idx == active_idx,
            }
        })
        .collect()
}

fn companion_post_json(
    host: &str,
    companion_port: u16,
    path: &str,
    body_val: &serde_json::Value,
    identity: &ClientIdentity,
    expected_host_pin: &str,
    timeout: Duration,
) -> Result<(u16, serde_json::Value)> {
    let body = body_val.to_string();
    let tls_cfg = identity.rustls_config_pinned(Some(expected_host_pin))?;
    let tcp = connect_with_timeout(host, companion_port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    let server_name = ServerName::try_from("localhost".to_owned())
        .map_err(|e| anyhow::anyhow!("invalid server name: {e}"))?;
    let conn = rustls::ClientConnection::new(tls_cfg, server_name)?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);
    let authority = http_authority(&host, companion_port);
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {authority}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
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
    let (head, resp_body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| anyhow::anyhow!("companion {path} returned no headers"))?;
    let status_code: u16 = head
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let parsed = serde_json::from_str(resp_body.trim()).unwrap_or(serde_json::Value::Null);
    Ok((status_code, parsed))
}

fn companion_port_for_session() -> u16 {
    std::env::var("PIULINK_COMPANION_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .unwrap_or(48011)
}

pub fn fetch_companion_display_tabs(
    cfg: &PlayerConfig,
    timeout: Duration,
) -> Result<Vec<crate::ipc::DisplayTabItem>> {
    let host = cfg.target_host();
    if host.trim().is_empty() {
        bail!("empty target host");
    }
    let store_key = pinned_host_store_key(&host, None);
    let host_pin = resolve_host_pin_from(
        &pinned_hosts_path(),
        &host,
        store_key.as_deref(),
        cfg.host_pin.as_deref(),
    )?;
    let identity = ClientIdentity::load_or_create()?;
    let inv = companion_get_inventory(&host, companion_port_for_session(), &identity, &host_pin, timeout)?;
    let sess = cfg
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|sid| {
            companion_post_json(
                &host,
                companion_port_for_session(),
                "/v1/displays/session",
                &serde_json::json!({ "sessionId": sid, "action": "list" }),
                &identity,
                &host_pin,
                timeout,
            )
            .ok()
            .filter(|(code, _)| (200..300).contains(code))
            .map(|(_, val)| val)
        });
    let preferred = std::env::var("PIULINK_DISPLAY_ID")
        .ok()
        .filter(|s| !s.trim().is_empty());
    Ok(build_display_tabs_from_companion_json(
        &inv,
        sess.as_ref(),
        None,
        preferred.as_deref(),
    ))
}

pub fn switch_companion_display_tab(
    cfg: &PlayerConfig,
    display_index: u32,
    display_id: &str,
    timeout: Duration,
) -> Result<Vec<crate::ipc::DisplayTabItem>> {
    let host = cfg.target_host();
    if host.trim().is_empty() {
        bail!("empty target host");
    }
    let store_key = pinned_host_store_key(&host, None);
    let host_pin = resolve_host_pin_from(
        &pinned_hosts_path(),
        &host,
        store_key.as_deref(),
        cfg.host_pin.as_deref(),
    )?;
    let identity = ClientIdentity::load_or_create()?;

    let mut target_id = display_id.trim().to_owned();
    if target_id.is_empty() {
        let inv = companion_get_inventory(&host, companion_port_for_session(), &identity, &host_pin, timeout)?;
        let tabs = build_display_tabs_from_companion_json(&inv, None, None, None);
        if let Some(found) = tabs.get(display_index as usize) {
            target_id = found.id.clone();
        }
    }
    if target_id.is_empty() {
        bail!("未找到目标屏幕标识");
    }

    let mut session_capture_resp: Option<serde_json::Value> = None;
    let mut switched = false;
    if let Some(sid) = cfg
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let (code, resp) = companion_post_json(
            &host,
            companion_port_for_session(),
            "/v1/displays/session",
            &serde_json::json!({
                "sessionId": sid,
                "action": "capture",
                "key": target_id,
            }),
            &identity,
            &host_pin,
            timeout,
        )?;
        if (200..300).contains(&code) {
            switched = true;
            session_capture_resp = Some(resp);
        } else {
            let err_code = resp.get("error").and_then(|v| v.as_str()).unwrap_or("");
            if err_code != "unsupported_session_action" && code != 404 {
                bail!("热切屏失败（{code}）：{err_code}");
            }
        }
    }

    if !switched {
        let req_id = cfg
            .session_id
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let payload = build_display_select_payload(&req_id, Some(&target_id), 0, false, "");
        let (code, resp) = companion_post_json(
            &host,
            companion_port_for_session(),
            "/v1/displays/select",
            &payload,
            &identity,
            &host_pin,
            timeout,
        )?;
        if !(200..300).contains(&code) {
            let err_msg = resp
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("select_failed");
            bail!("切屏请求未成功（{code}）：{err_msg}");
        }
    }

    let inv = companion_get_inventory(&host, companion_port_for_session(), &identity, &host_pin, timeout)
        .unwrap_or(serde_json::Value::Null);
    Ok(build_display_tabs_from_companion_json(
        &inv,
        session_capture_resp.as_ref(),
        Some(&target_id),
        None,
    ))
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
        let now = UnixTime::now();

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
        let now = UnixTime::now();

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

    #[test]
    fn rustls_config_pinned_fails_closed_without_valid_pin() {
        let generated = generate_client_identity(None, None).unwrap();
        let identity = ClientIdentity {
            cert_pem: generated.cert_pem,
            key_pem: generated.pkcs8_pem.to_vec(),
            fingerprint: "0".repeat(64),
        };
        assert!(identity.rustls_config_pinned(None).is_err());
        assert!(identity.rustls_config_pinned(Some("")).is_err());
        assert!(identity.rustls_config_pinned(Some("not-hex")).is_err());
        assert!(identity.rustls_config_pinned(Some(&"a".repeat(64))).is_ok());
    }

    #[test]
    fn pinned_hosts_store_enforces_pinning_and_rejects_rotation_mismatch() {
        let tmp = std::env::temp_dir().join(format!("piulink-pin-test-{}", uuid::Uuid::new_v4()));
        let store = tmp.join("pinned_hosts.json");
        let pin_a = "A".repeat(64);
        let pin_b = "B".repeat(64);

        assert!(resolve_host_pin_from(&store, "192.168.1.50", Some("192.168.1.50"), None).is_err());
        assert!(verify_or_pin_host_at(&store, Some("192.168.1.50"), &pin_a, false).is_err());
        assert_eq!(
            verify_or_pin_host_at(&store, Some("192.168.1.50"), &pin_a, true).unwrap(),
            pin_a
        );
        assert_eq!(
            resolve_host_pin_from(&store, "192.168.1.50", Some("192.168.1.50"), None).unwrap(),
            pin_a
        );
        assert!(verify_or_pin_host_at(&store, Some("192.168.1.50"), &pin_b, true).is_err());
        assert!(
            resolve_host_pin_from(&store, "192.168.1.50", Some("192.168.1.50"), Some(&pin_b))
                .is_err()
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resolve_host_pin_falls_back_to_sibling_device_pins_json() {
        let tmp = std::env::temp_dir().join(format!("piulink-pin-fallback-{}", uuid::Uuid::new_v4()));
        let _ = fs::create_dir_all(&tmp);
        let store = tmp.join("pinned_hosts.json");
        let legacy = tmp.join("device_pins.json");
        let host_id = "11111111-2222-4333-8444-555555555555";
        let pin_a = "c".repeat(64);

        let err = resolve_host_pin_from(&store, "192.168.1.50", Some(&format!("id:{host_id}")), None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("re-authorize this host in PiuLink (one-tap)"));

        fs::write(&legacy, format!("{{\"{host_id}\": \"{pin_a}\"}}")).unwrap();
        assert_eq!(
            resolve_host_pin_from(&store, "192.168.1.50", Some(&format!("id:{host_id}")), None)
                .unwrap(),
            pin_a.to_ascii_uppercase()
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn pinned_verifier_enforces_certificate_validity_window_with_skew() {
        let (leaf, spki_pin, _) = test_certificate();
        let name = ServerName::try_from("localhost").unwrap();
        let verifier = PinnedHostCertVerifier {
            expected_sha256_upper: spki_pin,
        };
        let (_, parsed) = x509_parser::parse_x509_certificate(leaf.as_ref()).unwrap();
        let nb = parsed.validity().not_before.timestamp();
        let na = parsed.validity().not_after.timestamp();

        // Within validity window and within +-300s clock skew succeeds.
        let valid_now = UnixTime::since_unix_epoch(Duration::from_secs(u64::try_from(nb + 60).unwrap_or(0)));
        assert!(verifier.verify_server_cert(&leaf, &[], &name, &[], valid_now).is_ok());

        let skew_before = UnixTime::since_unix_epoch(Duration::from_secs(u64::try_from((nb - 200).max(0)).unwrap_or(0)));
        assert!(verifier.verify_server_cert(&leaf, &[], &name, &[], skew_before).is_ok());

        let skew_after = UnixTime::since_unix_epoch(Duration::from_secs(u64::try_from(na + 200).unwrap_or(0)));
        assert!(verifier.verify_server_cert(&leaf, &[], &name, &[], skew_after).is_ok());

        // Outside +-300s clock skew is rejected.
        if nb > 1000 {
            let too_early = UnixTime::since_unix_epoch(Duration::from_secs(u64::try_from(nb - 600).unwrap()));
            assert!(verifier.verify_server_cert(&leaf, &[], &name, &[], too_early).is_err());
        }
        let expired = UnixTime::since_unix_epoch(Duration::from_secs(u64::try_from(na + 600).unwrap_or(u64::MAX)));
        assert!(verifier.verify_server_cert(&leaf, &[], &name, &[], expired).is_err());
    }

    #[test]
    fn loopback_p2p_explicit_pin_does_not_collide_in_pin_store() {
        let tmp = std::env::temp_dir().join(format!("piulink-loopback-pin-{}", uuid::Uuid::new_v4()));
        let store = tmp.join("pinned_hosts.json");
        let pin_host1 = "A".repeat(64);
        let pin_host2 = "B".repeat(64);

        // Bare loopback has store_key = None unless logical host ID is supplied.
        assert_eq!(pinned_host_store_key("127.0.0.1", None), None);
        assert_eq!(pinned_host_store_key("localhost", None), None);
        assert_eq!(pinned_host_store_key("::1", None), None);
        assert_eq!(
            pinned_host_store_key("127.0.0.1", Some("Host-UUID-1")).as_deref(),
            Some("id:host-uuid-1")
        );

        // Two different P2P hosts tunneled over 127.0.0.1 with explicit --host-pin succeed without colliding.
        assert_eq!(
            resolve_host_pin_from(&store, "127.0.0.1", None, Some(&pin_host1)).unwrap(),
            pin_host1
        );
        assert_eq!(
            resolve_host_pin_from(&store, "127.0.0.1", None, Some(&pin_host2)).unwrap(),
            pin_host2
        );
        assert!(!store.exists(), "ephemeral loopback pins must not pollute pinned_hosts.json");

        // Logical host IDs isolate cleanly in pinned_hosts.json even when both tunnel through 127.0.0.1.
        let k1 = pinned_host_store_key("127.0.0.1", Some("host-1")).unwrap();
        let k2 = pinned_host_store_key("127.0.0.1", Some("host-2")).unwrap();
        verify_or_pin_host_at(&store, Some(&k1), &pin_host1, true).unwrap();
        verify_or_pin_host_at(&store, Some(&k2), &pin_host2, true).unwrap();
        assert_eq!(resolve_host_pin_from(&store, "127.0.0.1", Some(&k1), None).unwrap(), pin_host1);
        assert_eq!(resolve_host_pin_from(&store, "127.0.0.1", Some(&k2), None).unwrap(), pin_host2);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn authorize_device_access_rejects_unpinned_host_without_explicit_pin_or_tofu() {
        let tmp = std::env::temp_dir().join(format!("piulink-auth-pin-{}", uuid::Uuid::new_v4()));
        let store = tmp.join("pinned_hosts.json");
        let pin_a = "C".repeat(64);
        let pin_b = "D".repeat(64);

        // Unpinned host with trust_first_use=false fails closed without invoking plaintext 0x02 probe.
        let err = resolve_authorize_pin_with_tofu(&store, "192.168.1.99", None, None, false, || {
            panic!("plaintext 0x02 probe must not be called when unpinned and TOFU is disabled");
        });
        assert!(err.is_err());

        // Explicit pin succeeds without invoking 0x02 probe.
        let (pin, used_tofu) = resolve_authorize_pin_with_tofu(
            &store,
            "192.168.1.99",
            None,
            Some(&pin_a),
            false,
            || panic!("0x02 probe must not run when explicit pin is provided"),
        )
        .unwrap();
        assert_eq!(pin, pin_a);
        assert!(!used_tofu);

        // With trust_first_use=true on unpinned host, 0x02 probe runs.
        let (tofu_pin, used_tofu) = resolve_authorize_pin_with_tofu(
            &store,
            "192.168.1.99",
            None,
            None,
            true,
            || Ok(pin_a.clone()),
        )
        .unwrap();
        assert_eq!(tofu_pin, pin_a);
        assert!(used_tofu);

        // Once pinned, passing a conflicting explicit_pin must fail closed even with trust_first_use=true.
        verify_or_pin_host_at(&store, Some("192.168.1.99"), &pin_a, true).unwrap();
        let mismatch = resolve_authorize_pin_with_tofu(
            &store,
            "192.168.1.99",
            None,
            Some(&pin_b),
            true,
            || panic!("0x02 probe must not bypass conflicting explicit pin"),
        );
        assert!(mismatch.is_err());

        // Once pinned, omitting explicit_pin returns the pinned key without running 0x02 probe.
        let (saved_pin, saved_tofu) = resolve_authorize_pin_with_tofu(
            &store,
            "192.168.1.99",
            None,
            None,
            true,
            || panic!("0x02 probe must not run for already-pinned host"),
        )
        .unwrap();
        assert_eq!(saved_pin, pin_a);
        assert!(!saved_tofu);

        let _ = fs::remove_dir_all(&tmp);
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

    #[test]
    fn build_display_tabs_preserves_stable_capture_order_and_overlays_session_capture() {
        let inventory: serde_json::Value = serde_json::from_str(
            r#"{"displays":[
                {"captureIndex":1,"deviceId":"\\\\.\\DISPLAY2","name":"LG UltraGear","width":2560,"height":1440,"isPrimary":false,"isVirtual":false,"isSelected":true,"sessionOutputKey":"bbbb"},
                {"captureIndex":0,"deviceId":"\\\\.\\DISPLAY1","name":"DELL U2723QE","width":3840,"height":2160,"isPrimary":true,"isVirtual":false,"isSelected":false,"sessionOutputKey":"aaaa"}
            ]}"#,
        )
        .unwrap();
        let session_resp: serde_json::Value = serde_json::from_str(
            r#"{"outputs":[
                {"key":"aaaa","name":"DELL U2723QE","active":true,"captureAllowed":true,"capture":true},
                {"key":"bbbb","name":"LG UltraGear","active":true,"captureAllowed":true,"capture":false},
                {"key":"cccc","name":"Disabled VDD","active":false,"captureAllowed":false,"capture":false}
            ]}"#,
        )
        .unwrap();

        let tabs = build_display_tabs_from_companion_json(
            &inventory,
            Some(&session_resp),
            None,
            None,
        );
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].index, 0);
        assert_eq!(tabs[0].id, r"\\.\DISPLAY1");
        assert_eq!(tabs[0].title, "1 · DELL U2723QE");
        assert!(tabs[0].is_primary);
        assert!(tabs[0].current);

        assert_eq!(tabs[1].index, 1);
        assert_eq!(tabs[1].id, r"\\.\DISPLAY2");
        assert_eq!(tabs[1].title, "2 · LG UltraGear");
        assert!(!tabs[1].is_primary);
        assert!(!tabs[1].current);

        // Switching active display keeps tab order 0 and 1 identical.
        let switched = build_display_tabs_from_companion_json(
            &inventory,
            None,
            Some(r"\\.\DISPLAY2"),
            None,
        );
        assert_eq!(switched[0].id, r"\\.\DISPLAY1");
        assert!(!switched[0].current);
        assert_eq!(switched[1].id, r"\\.\DISPLAY2");
        assert!(switched[1].current);
    }
}
