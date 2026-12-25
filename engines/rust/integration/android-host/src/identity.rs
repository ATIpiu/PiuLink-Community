use anyhow::{ensure, Context, Result};
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::RsaPrivateKey;
use rustls::client::danger::HandshakeSignatureValid;
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::sign::{CertifiedKey, SingleCertAndKey};
use rustls::{DigitallySignedStruct, DistinguishedName, ServerConfig, SignatureScheme};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use uuid::Uuid;
use x509_parser::parse_x509_certificate;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct IdentityFile {
    unique_id: String,
    cert_pem: String,
    key_pem: String,
    #[serde(default)]
    access_password: String,
}

fn generate_access_password() -> String {
    use rand::Rng;
    let code: u32 = rand::thread_rng().gen_range(100_000..1_000_000);
    format!("{code:06}")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairedPeer {
    pub uuid: String,
    pub name: String,
    pub cert_pem: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct PairedClientsFile {
    peers: Vec<PairedPeer>,
}

/// Parses a single X.509 certificate from PEM bytes.
pub fn parse_single_cert_der(pem: &[u8]) -> Result<CertificateDer<'static>> {
    let certs = rustls_pemfile::certs(&mut &pem[..]).collect::<std::io::Result<Vec<_>>>()?;
    ensure!(certs.len() == 1, "expected exactly one X.509 certificate");
    Ok(certs.into_iter().next().unwrap())
}

/// Computes the uppercase 64-char SHA-256 hex fingerprint of a DER certificate.
pub fn cert_sha256_hex(der: &[u8]) -> String {
    hex::encode_upper(Sha256::digest(der))
}

#[derive(Debug)]
struct LivePinnedClientVerifier {
    trusted: Arc<RwLock<HashSet<Vec<u8>>>>,
    algs: WebPkiSupportedAlgorithms,
}

impl LivePinnedClientVerifier {
    fn verify_spki_fallback(
        &self,
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
        payload: &[u8],
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        let (_, parsed) = parse_x509_certificate(cert.as_ref()).map_err(|_| {
            rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding)
        })?;
        let key_bytes = parsed.tbs_certificate.subject_pki.subject_public_key.data.as_ref();
        let candidates = self
            .algs
            .mapping
            .iter()
            .find(|(scheme, _)| *scheme == dss.scheme)
            .map(|(_, list)| *list)
            .ok_or(rustls::Error::PeerIncompatible(
                rustls::PeerIncompatible::NoSignatureSchemesInCommon,
            ))?;
        for alg in candidates {
            if alg
                .verify_signature(key_bytes, payload, dss.signature())
                .is_ok()
            {
                return Ok(HandshakeSignatureValid::assertion());
            }
        }
        Err(rustls::Error::InvalidCertificate(
            rustls::CertificateError::BadSignature,
        ))
    }
}

impl ClientCertVerifier for LivePinnedClientVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, rustls::Error> {
        let guard = self.trusted.read().unwrap();
        if guard.contains(end_entity.as_ref()) {
            Ok(ClientCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        match verify_tls12_signature(message, cert, dss, &self.algs) {
            Ok(ok) => Ok(ok),
            Err(rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature)) => Err(
                rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature),
            ),
            Err(_) => self.verify_spki_fallback(cert, dss, message),
        }
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        if !matches!(
            dss.scheme,
            SignatureScheme::RSA_PSS_SHA256
                | SignatureScheme::RSA_PSS_SHA384
                | SignatureScheme::RSA_PSS_SHA512
                | SignatureScheme::ECDSA_NISTP256_SHA256
                | SignatureScheme::ECDSA_NISTP384_SHA384
                | SignatureScheme::ECDSA_NISTP521_SHA512
                | SignatureScheme::ED25519
                | SignatureScheme::ED448
        ) {
            return Err(rustls::Error::PeerMisbehaved(
                rustls::PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme,
            ));
        }
        match verify_tls13_signature(message, cert, dss, &self.algs) {
            Ok(ok) => Ok(ok),
            Err(rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature)) => Err(
                rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature),
            ),
            Err(_) => self.verify_spki_fallback(cert, dss, message),
        }
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

#[derive(Debug)]
struct AnyClientCertVerifier {
    algs: WebPkiSupportedAlgorithms,
}

impl ClientCertVerifier for AnyClientCertVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, rustls::Error> {
        parse_x509_certificate(end_entity.as_ref()).map_err(|_| {
            rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding)
        })?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        match verify_tls12_signature(message, cert, dss, &self.algs) {
            Ok(ok) => Ok(ok),
            Err(rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature)) => Err(
                rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature),
            ),
            Err(_) => {
                let helper = LivePinnedClientVerifier {
                    trusted: Arc::new(RwLock::new(HashSet::new())),
                    algs: self.algs,
                };
                helper.verify_spki_fallback(cert, dss, message)
            }
        }
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        match verify_tls13_signature(message, cert, dss, &self.algs) {
            Ok(ok) => Ok(ok),
            Err(rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature)) => Err(
                rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature),
            ),
            Err(_) => {
                let helper = LivePinnedClientVerifier {
                    trusted: Arc::new(RwLock::new(HashSet::new())),
                    algs: self.algs,
                };
                helper.verify_spki_fallback(cert, dss, message)
            }
        }
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

pub struct HostIdentity {
    pub unique_id: String,
    pub cert_pem: Vec<u8>,
    pub cert_der: CertificateDer<'static>,
    pub cert_signature: Vec<u8>,
    pub fingerprint: String,
    pub signing_key: RsaPrivateKey,
    id_path: PathBuf,
    key_pem: String,
    access_password: RwLock<String>,
    resolver: Arc<SingleCertAndKey>,
    paired_path: PathBuf,
    peers: Mutex<Vec<PairedPeer>>,
    trusted_ders: Arc<RwLock<HashSet<Vec<u8>>>>,
    password_backoff: Mutex<HashMap<String, (u32, Option<Instant>, Instant)>>,
}

impl HostIdentity {
    /// Loads or creates the persistent Android Host identity under `data_dir/android-host/`.
    pub fn open_or_create(data_dir: &Path) -> Result<Self> {
        let dir = data_dir.join("android-host");
        fs::create_dir_all(&dir)?;
        let id_path = dir.join("identity.json");
        let paired_path = dir.join("paired_clients.json");

        let id_file: IdentityFile = if id_path.try_exists()? {
            let raw = fs::read(&id_path).context("failed to read identity.json")?;
            let mut parsed: IdentityFile =
                serde_json::from_slice(&raw).context("failed to parse identity.json")?;
            if parsed.access_password.trim().is_empty() {
                parsed.access_password = generate_access_password();
                let _ = write_json_atomic(&id_path, &parsed);
            }
            parsed
        } else {
            let generated = piulink_client_core::generate_client_identity(None, None)
                .map_err(|e| anyhow::anyhow!("failed to generate host X.509 identity: {e}"))?;
            let cert_pem = String::from_utf8(generated.cert_pem)
                .context("generated certificate PEM is not UTF-8")?;
            let key_pem = String::from_utf8(generated.pkcs8_pem.to_vec())
                .context("generated private key PEM is not UTF-8")?;
            let file = IdentityFile {
                unique_id: Uuid::new_v4().to_string(),
                cert_pem,
                key_pem,
                access_password: generate_access_password(),
            };
            write_json_atomic(&id_path, &file)?;
            file
        };

        let cert_pem = id_file.cert_pem.into_bytes();
        let cert_der = parse_single_cert_der(&cert_pem)?;
        let (_, x509) = parse_x509_certificate(cert_der.as_ref())
            .map_err(|_| anyhow::anyhow!("invalid host X.509 certificate"))?;
        let cert_signature = x509.signature_value.data.to_vec();
        let fingerprint = cert_sha256_hex(x509.public_key().raw);

        let signing_key = RsaPrivateKey::from_pkcs8_pem(&id_file.key_pem)
            .or_else(|_| RsaPrivateKey::from_pkcs1_pem(&id_file.key_pem))
            .context("invalid host RSA private key")?;
        let tls_key = rustls_pemfile::private_key(&mut id_file.key_pem.as_bytes())?
            .context("missing private key in identity.json")?;
        #[allow(deprecated)]
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let certified = CertifiedKey::from_der(
            vec![cert_der.clone()],
            tls_key,
            &provider,
        )
        .context("host certificate and private key mismatch")?;
        let resolver = Arc::new(SingleCertAndKey::from(certified));

        let peers: Vec<PairedPeer> = if paired_path.try_exists()? {
            let raw = fs::read(&paired_path).context("failed to read paired_clients.json")?;
            let parsed: PairedClientsFile =
                serde_json::from_slice(&raw).context("failed to parse paired_clients.json")?;
            parsed.peers
        } else {
            let empty = PairedClientsFile::default();
            write_json_atomic(&paired_path, &empty)?;
            Vec::new()
        };

        let mut trusted = HashSet::new();
        for peer in &peers {
            if peer.enabled {
                if let Ok(der) = parse_single_cert_der(peer.cert_pem.as_bytes()) {
                    trusted.insert(der.as_ref().to_vec());
                }
            }
        }

        Ok(Self {
            unique_id: id_file.unique_id,
            cert_pem,
            cert_der,
            cert_signature,
            fingerprint,
            signing_key,
            id_path,
            key_pem: id_file.key_pem,
            access_password: RwLock::new(id_file.access_password),
            resolver,
            paired_path,
            peers: Mutex::new(peers),
            trusted_ders: Arc::new(RwLock::new(trusted)),
            password_backoff: Mutex::new(HashMap::new()),
        })
    }

    pub fn access_password(&self) -> String {
        self.access_password
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Generates and persists a fresh 6-digit access password, clearing failed backoff lockouts.
    pub fn rotate_access_password(&self) -> Result<String> {
        let prev = self.access_password();
        let mut next = generate_access_password();
        for _ in 0..8 {
            if next != prev {
                break;
            }
            next = generate_access_password();
        }
        let updated = IdentityFile {
            unique_id: self.unique_id.clone(),
            cert_pem: String::from_utf8_lossy(&self.cert_pem).into_owned(),
            key_pem: self.key_pem.clone(),
            access_password: next.clone(),
        };
        write_json_atomic(&self.id_path, &updated)?;
        *self
            .access_password
            .write()
            .unwrap_or_else(|e| e.into_inner()) = next.clone();
        self.password_backoff
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        Ok(next)
    }

    pub fn verify_access_password(&self, peer_key: &str, candidate: &str) -> bool {
        const MAX_BACKOFF_ENTRIES: usize = 256;
        const IDLE_TTL: Duration = Duration::from_secs(600);
        let expected = self.access_password();

        Self::verify_access_password_inner(
            &self.password_backoff,
            &expected,
            peer_key,
            candidate,
            Instant::now(),
            MAX_BACKOFF_ENTRIES,
            IDLE_TTL,
        )
    }

    fn verify_access_password_inner(
        backoff_mutex: &Mutex<HashMap<String, (u32, Option<Instant>, Instant)>>,
        expected_password: &str,
        peer_key: &str,
        candidate: &str,
        now: Instant,
        max_entries: usize,
        idle_ttl: Duration,
    ) -> bool {
        use subtle::ConstantTimeEq;

        let bucket_key = normalize_backoff_peer_key(peer_key);
        let mut guard = backoff_mutex.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, &mut (_, until, last_seen)| {
            until.is_some_and(|u| u > now)
                || now.saturating_duration_since(last_seen) < idle_ttl
        });

        if let Some(&(_, Some(until), _)) = guard.get(&bucket_key) {
            if now < until {
                return false;
            }
        }

        if !guard.contains_key(&bucket_key) && guard.len() >= max_entries {
            let evictable_key = guard
                .iter()
                .filter(|(_, (_, until, _))| until.map_or(true, |u| u <= now))
                .min_by_key(|(_, (_, _, last_seen))| *last_seen)
                .map(|(k, _)| k.clone());
            if let Some(oldest_unlocked) = evictable_key {
                guard.remove(&oldest_unlocked);
            } else {
                // Every slot holds an active lockout (`until > now`): never evict an active
                // lockout and fail closed so an attacker cannot bypass backoff via table saturation.
                return false;
            }
        }

        let a = expected_password.trim().as_bytes();
        let b = candidate.trim().as_bytes();
        let ok = !a.is_empty() && a.len() == b.len() && bool::from(a.ct_eq(b));
        if ok {
            guard.remove(&bucket_key);
        } else {
            let entry = guard
                .entry(bucket_key)
                .or_insert((0, None, now));
            entry.0 = entry.0.saturating_add(1);
            entry.2 = now;
            if entry.0 >= 5 {
                let shift = (entry.0 - 5).min(6);
                let secs = (5u64 << shift).min(300);
                entry.1 = Some(now + Duration::from_secs(secs));
            }
        }
        ok
    }

    /// Builds a rustls `ServerConfig` accepting any valid client certificate so Companion
    /// Device Access v1 can extract and authorize the candidate certificate.
    pub fn build_candidate_tls_server_config(&self) -> Result<Arc<ServerConfig>> {
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let verifier = Arc::new(AnyClientCertVerifier {
            algs: provider.signature_verification_algorithms,
        });
        let config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .context("failed to select TLS versions")?
            .with_client_cert_verifier(verifier)
            .with_cert_resolver(self.resolver.clone());
        Ok(Arc::new(config))
    }

    /// Enrolls a client certificate from raw DER bytes into the live paired set.
    pub fn add_peer_der(&self, name: &str, cert_der: &[u8]) -> Result<String> {
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD.encode(cert_der);
        let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
        for chunk in b64.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(chunk).unwrap_or(""));
            pem.push('\n');
        }
        pem.push_str("-----END CERTIFICATE-----\n");
        self.add_peer(&pem, name)
    }

    /// Builds a rustls `ServerConfig` enforcing mTLS against the live paired client set.
    pub fn build_mtls_server_config(&self) -> Result<Arc<ServerConfig>> {
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let verifier = Arc::new(LivePinnedClientVerifier {
            trusted: Arc::clone(&self.trusted_ders),
            algs: provider.signature_verification_algorithms,
        });
        let config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .context("failed to select TLS versions")?
            .with_client_cert_verifier(verifier)
            .with_cert_resolver(self.resolver.clone());
        Ok(Arc::new(config))
    }

    /// Lists all paired peers in PiuLink JSON format.
    pub fn list_peers(&self) -> Value {
        let peers = self.peers.lock().unwrap();
        let named_certs: Vec<Value> = peers
            .iter()
            .map(|p| {
                let fp = parse_single_cert_der(p.cert_pem.as_bytes())
                    .map(|der| cert_sha256_hex(der.as_ref()))
                    .unwrap_or_default();
                json!({
                    "uuid": p.uuid,
                    "name": p.name,
                    "enabled": p.enabled,
                    "fingerprint": fp,
                })
            })
            .collect();
        json!({
            "status": true,
            "named_certs": named_certs,
        })
    }

    pub fn paired_count(&self) -> usize {
        self.peers
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.enabled)
            .count()
    }

    /// Adds or updates a paired peer certificate and persists `paired_clients.json`.
    pub fn add_peer(&self, cert_pem: &str, name: &str) -> Result<String> {
        let der = parse_single_cert_der(cert_pem.as_bytes())?;
        let mut peers = self.peers.lock().unwrap();
        let display_name = if name.trim().is_empty() {
            "Paired Client".to_owned()
        } else {
            name.trim().to_owned()
        };

        for existing in peers.iter_mut() {
            if let Ok(existing_der) = parse_single_cert_der(existing.cert_pem.as_bytes()) {
                if existing_der.as_ref() == der.as_ref() {
                    existing.enabled = true;
                    existing.name = display_name;
                    let uuid = existing.uuid.clone();
                    self.persist_peers_locked(&peers)?;
                    return Ok(uuid);
                }
            }
        }

        let uuid = Uuid::new_v4().to_string();
        peers.push(PairedPeer {
            uuid: uuid.clone(),
            name: display_name,
            cert_pem: cert_pem.to_owned(),
            enabled: true,
        });
        self.persist_peers_locked(&peers)?;
        Ok(uuid)
    }

    /// Removes a paired peer by UUID.
    pub fn remove_peer(&self, uuid: &str) -> Result<bool> {
        let mut peers = self.peers.lock().unwrap();
        let before = peers.len();
        peers.retain(|p| !p.uuid.eq_ignore_ascii_case(uuid));
        let removed = peers.len() != before;
        if removed {
            self.persist_peers_locked(&peers)?;
        }
        Ok(removed)
    }

    /// Removes a paired peer matching a DER certificate (used by `/unpair`).
    pub fn remove_peer_by_cert(&self, cert_der: &[u8]) -> Result<bool> {
        let mut peers = self.peers.lock().unwrap();
        let before = peers.len();
        peers.retain(|p| {
            parse_single_cert_der(p.cert_pem.as_bytes())
                .map(|d| d.as_ref() != cert_der)
                .unwrap_or(true)
        });
        let removed = peers.len() != before;
        if removed {
            self.persist_peers_locked(&peers)?;
        }
        Ok(removed)
    }

    /// Returns whether the given DER certificate belongs to an enabled paired peer.
    pub fn is_cert_paired(&self, cert_der: &[u8]) -> bool {
        self.trusted_ders.read().unwrap().contains(cert_der)
    }

    /// Looks up the display name for a paired peer's DER certificate.
    pub fn peer_name_for_cert(&self, cert_der: &[u8]) -> Option<String> {
        let peers = self.peers.lock().unwrap();
        for p in peers.iter() {
            if let Ok(der) = parse_single_cert_der(p.cert_pem.as_bytes()) {
                if der.as_ref() == cert_der {
                    return Some(p.name.clone());
                }
            }
        }
        None
    }

    fn persist_peers_locked(&self, peers: &[PairedPeer]) -> Result<()> {
        let file = PairedClientsFile {
            peers: peers.to_vec(),
        };
        write_json_atomic(&self.paired_path, &file)?;
        let mut trusted = self.trusted_ders.write().unwrap();
        trusted.clear();
        for peer in peers {
            if peer.enabled {
                if let Ok(der) = parse_single_cert_der(peer.cert_pem.as_bytes()) {
                    trusted.insert(der.as_ref().to_vec());
                }
            }
        }
        Ok(())
    }
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let dir = path.parent().context("missing parent directory")?;
    fs::create_dir_all(dir)?;
    let tmp = path.with_extension(format!("tmp.{}", Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(value)?;
    fs::write(&tmp, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    if let Err(err) = fs::rename(&tmp, path) {
        // On Windows, rename fails if target exists; fall back to direct overwrite.
        let _ = fs::remove_file(&tmp);
        fs::write(path, &bytes)
            .with_context(|| format!("failed to persist {}: {err}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
    }
    Ok(())
}

fn normalize_backoff_peer_key(peer_key: &str) -> String {
    use std::net::{IpAddr, SocketAddr};

    let trimmed = peer_key.trim();
    let parsed_ip = trimmed
        .parse::<SocketAddr>()
        .map(|sa| sa.ip())
        .ok()
        .or_else(|| {
            let unbracketed = trimmed
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .unwrap_or(trimmed);
            let without_zone = unbracketed
                .split_once('%')
                .map(|(ip, _)| ip)
                .unwrap_or(unbracketed);
            without_zone.parse::<IpAddr>().ok()
        });

    match parsed_ip {
        Some(IpAddr::V4(v4)) => v4.to_string(),
        Some(IpAddr::V6(v6)) => {
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                mapped_v4.to_string()
            } else {
                let segs = v6.segments();
                format!(
                    "v6:{:04x}:{:04x}:{:04x}:{:04x}::/64",
                    segs[0], segs[1], segs[2], segs[3]
                )
            }
        }
        None => trimmed.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv6_addresses_share_same_slash64_backoff_bucket() {
        let backoff = Mutex::new(HashMap::new());
        let now = Instant::now();
        let ttl = Duration::from_secs(600);
        for i in 0..5 {
            let peer = format!("2001:db8:abcd:1234::{:x}", i + 1);
            assert!(!HostIdentity::verify_access_password_inner(
                &backoff, "654321", &peer, "000000", now, 16, ttl
            ));
        }
        // A 6th host address inside the same /64 must immediately hit the active lockout even with valid password.
        assert!(!HostIdentity::verify_access_password_inner(
            &backoff,
            "654321",
            "2001:db8:abcd:1234:ffff:eeee:dddd:cccc%wlan0",
            "654321",
            now + Duration::from_secs(1),
            16,
            ttl,
        ));
    }

    #[test]
    fn active_lockouts_are_never_evicted_by_peer_spray() {
        let backoff = Mutex::new(HashMap::new());
        let t0 = Instant::now();
        let ttl = Duration::from_secs(600);
        let max_entries = 4;

        // Lock out victim IP (5 failures -> locked until t0 + 5s).
        for _ in 0..5 {
            assert!(!HostIdentity::verify_access_password_inner(
                &backoff, "654321", "192.168.1.50", "111111", t0, max_entries, ttl
            ));
        }
        // Spray single failures from 10 other IPs at t0 + 1s: unlocked entries rotate,
        // but 192.168.1.50 must remain locked out.
        for i in 0..10 {
            let spray_ip = format!("10.0.0.{}", i + 1);
            assert!(!HostIdentity::verify_access_password_inner(
                &backoff,
                "654321",
                &spray_ip,
                "111111",
                t0 + Duration::from_secs(1),
                max_entries,
                ttl,
            ));
        }
        assert!(!HostIdentity::verify_access_password_inner(
            &backoff,
            "654321",
            "192.168.1.50",
            "654321",
            t0 + Duration::from_secs(2),
            max_entries,
            ttl,
        ));
        // Once lockout expires (t0 + 6s), valid password succeeds.
        assert!(HostIdentity::verify_access_password_inner(
            &backoff,
            "654321",
            "192.168.1.50",
            "654321",
            t0 + Duration::from_secs(6),
            max_entries,
            ttl,
        ));
    }
}
