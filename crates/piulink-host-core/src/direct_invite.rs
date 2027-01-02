//! Pure-Rust P2P Direct Invite rendezvous poller and `piulink-direct.exe` spawner.

use crate::access_authority::{compute_invite_room, DeviceAccessAuthority};
use crate::config::HostConfig;
use crate::diagnostics::detect_lan_ipv4;
use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::{STANDARD as BASE64_STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use rsa::pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey};
use rsa::pkcs1v15::{Signature as Pkcs1v15Signature, VerifyingKey};
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use rsa::signature::Verifier;
use rsa::{Oaep, RsaPrivateKey, RsaPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

const MAX_CONCURRENT_PUNCHES: usize = 4;
const PRESENCE_RENEW_INTERVAL: Duration = Duration::from_secs(60);
const PUBLISH_BACKOFF_SECS: &[u64] = &[5, 15, 30, 60];
const ERROR_LOG_THROTTLE: Duration = Duration::from_secs(60);
const REVOKE_TIMEOUT: Duration = Duration::from_secs(5);
// Cover TunnelSession's full startup_timeout (30s) + POST_PATH_STARTUP_BUDGET (18s) = 48s
// (including v3 -> v2 ICE fallback, same-IP cooldown, and TCP relay fallback) plus spawn slack.
const UNREADY_SLOT_TIMEOUT: Duration = Duration::from_secs(55);

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub id: String,
    pub time: i64,
    pub cert: String,
    pub wrapped: String,
    pub signature: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingOffer {
    pub offer: Offer,
    pub ticket: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SidecarEvent {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    file_transfer_port: u16,
    #[serde(default)]
    reverse_file_transfer: bool,
}

// Only a verified host-side sidecar owns this endpoint. Do not persist it in
// the peer database: the same ephemeral port may later belong to another app.
type ReverseMap = HashMap<String, (uuid::Uuid, u16)>;

fn reverse_map() -> &'static Mutex<ReverseMap> {
    static ROUTES: std::sync::OnceLock<Mutex<ReverseMap>> = std::sync::OnceLock::new();
    ROUTES.get_or_init(|| Mutex::new(HashMap::new()))
}

struct ReverseRoute {
    fingerprint: String,
    generation: uuid::Uuid,
}

impl ReverseRoute {
    fn register(fingerprint: &str, event: &SidecarEvent) -> Option<Self> {
        if event.kind != "ready" || !event.reverse_file_transfer || event.file_transfer_port == 0
            || fingerprint.len() != 64 || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let route = Self {
            fingerprint: fingerprint.to_ascii_uppercase(),
            generation: uuid::Uuid::new_v4(),
        };
        reverse_map().lock().ok()?.insert(route.fingerprint.clone(), (route.generation, event.file_transfer_port));
        Some(route)
    }
}

impl Drop for ReverseRoute {
    fn drop(&mut self) {
        if let Ok(mut routes) = reverse_map().lock() {
            if routes.get(&self.fingerprint).is_some_and(|(id, _)| *id == self.generation) {
                routes.remove(&self.fingerprint);
            }
        }
    }
}

pub(crate) fn reverse_file_port(fingerprint: &str) -> Option<u16> {
    reverse_map().lock().ok()?.get(&fingerprint.to_ascii_uppercase()).map(|&(_, port)| port)
}

#[cfg(test)]
pub(crate) fn test_reverse_route(cert_der: &[u8], port: u16) -> impl Drop {
    let fp = try_offer_fingerprint(&BASE64_STANDARD.encode(cert_der)).unwrap();
    let ev: SidecarEvent = serde_json::from_value(serde_json::json!({
        "type": "ready", "fileTransferPort": port, "reverseFileTransfer": true
    })).unwrap();
    ReverseRoute::register(&fp, &ev).unwrap()
}

#[test]
fn reverse_port_is_bound_to_one_verified_offer_and_dies_with_the_sidecar() {
    let fp = "EC".repeat(32);
    let mut event: SidecarEvent = serde_json::from_str(
        r#"{"type":"ready","fileTransferPort":52341,"reverseFileTransfer":true}"#
    ).unwrap();
    let first = ReverseRoute::register(&fp, &event).unwrap();
    assert_eq!(reverse_file_port(&fp.to_lowercase()), Some(52341));
    assert!(reverse_file_port(&"AB".repeat(32)).is_none());
    event.file_transfer_port = 52342;
    let second = ReverseRoute::register(&fp, &event).unwrap();
    drop(first);
    assert_eq!(reverse_file_port(&fp), Some(52342));
    drop(second);
    assert!(reverse_file_port(&fp).is_none());
    event.reverse_file_transfer = false;
    assert!(ReverseRoute::register(&fp, &event).is_none());
    event.reverse_file_transfer = true;
    event.file_transfer_port = 0;
    assert!(ReverseRoute::register(&fp, &event).is_none());
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DirectSidecarLease {
    pub service_base: String,
    pub lease_id: String,
    pub ticket: String,
    pub transport_key: String,
    pub source_client_id: String,
    pub host_client_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DirectSidecarStart {
    pub role: String,
    pub client_id: String,
    pub lease: DirectSidecarLease,
    pub reverse_file_transfer: bool,
}

struct ActivePunch {
    #[allow(dead_code)]
    service_base: String,
    fingerprint: Option<String>,
    started_at: Instant,
    cancel: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl ActivePunch {
    fn new(service_base: String, fingerprint: Option<String>) -> Self {
        Self {
            service_base,
            fingerprint,
            started_at: Instant::now(),
            cancel: Arc::new(AtomicBool::new(false)),
            ready: Arc::new(AtomicBool::new(false)),
            done: Arc::new(AtomicBool::new(false)),
            child: Arc::new(Mutex::new(None)),
        }
    }

    fn cancel_and_kill(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.child.lock() {
            if let Some(child) = guard.as_mut() {
                let _ = child.kill();
            }
        }
    }

    fn cancel_and_kill_sync(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut child) = guard.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        self.done.store(true, Ordering::Release);
    }

    fn is_done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }
}

/// Removes finished slots and synchronously reclaims unready probe slots that have
/// exceeded `UNREADY_SLOT_TIMEOUT` without reaching the `ready` state.
fn prune_slots(slots: &mut Vec<ActivePunch>) {
    let mut kept = Vec::with_capacity(slots.len());
    for slot in slots.drain(..) {
        if slot.is_done() {
            continue;
        }
        if !slot.is_ready() && slot.started_at.elapsed() >= UNREADY_SLOT_TIMEOUT {
            slot.cancel_and_kill_sync();
            continue;
        }
        kept.push(slot);
    }
    *slots = kept;
}

/// Synchronously terminates and removes any active slot belonging to `cert_fp`
/// (case-insensitive) so reconnect retries from the same client certificate never
/// accumulate stale slots or exhaust `MAX_CONCURRENT_PUNCHES`.
fn reclaim_same_cert_slots(slots: &mut Vec<ActivePunch>, cert_fp: &str) -> usize {
    if cert_fp.is_empty() {
        return 0;
    }
    let mut reclaimed = 0usize;
    let mut kept = Vec::with_capacity(slots.len());
    for slot in slots.drain(..) {
        if slot
            .fingerprint
            .as_deref()
            .is_some_and(|e| e.eq_ignore_ascii_case(cert_fp))
        {
            slot.cancel_and_kill_sync();
            reclaimed += 1;
        } else {
            kept.push(slot);
        }
    }
    *slots = kept;
    reclaimed
}

/// Background runner managing one concurrent worker thread per configured PiuLink
/// rendezvous server (`POST {serviceBase}v1/publish` + `POST {serviceBase}v2/host`)
/// and spawning `piulink-direct.exe` for incoming P2P punch offers.
pub struct DirectInviteRunner {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl DirectInviteRunner {
    pub fn spawn(
        authority: Arc<Mutex<DeviceAccessAuthority>>,
        root_dir: PathBuf,
        direct_exe: PathBuf,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let handle = thread::Builder::new()
            .name("piulink-direct-invite-supervisor".to_string())
            .spawn(move || {
                run_supervisor_loop(authority, root_dir, direct_exe, stop_bg);
            })
            .ok();
        Self { stop, handle }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for DirectInviteRunner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Do not block forever on drop if a long-poll HTTP request is in flight.
        let _ = self.handle.take();
    }
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn sleep_interruptible(duration: Duration, stop: &AtomicBool) {
    let step = Duration::from_millis(200);
    let mut remaining = duration;
    while !remaining.is_zero() && !stop.load(Ordering::Relaxed) {
        let chunk = remaining.min(step);
        thread::sleep(chunk);
        remaining = remaining.saturating_sub(chunk);
    }
}

fn sleep_interruptible_dual(duration: Duration, stop_a: &AtomicBool, stop_b: &AtomicBool) {
    let step = Duration::from_millis(200);
    let mut remaining = duration;
    while !remaining.is_zero()
        && !stop_a.load(Ordering::Relaxed)
        && !stop_b.load(Ordering::Relaxed)
    {
        let chunk = remaining.min(step);
        thread::sleep(chunk);
        remaining = remaining.saturating_sub(chunk);
    }
}

/// Loads `root_dir/host.pem` (DER -> standard base64) and `root_dir/host-key.pem` (RSA private key).
pub fn load_host_rsa_identity(root_dir: &Path) -> Result<(String, RsaPrivateKey)> {
    let cert_path = root_dir.join("host.pem");
    let key_path = root_dir.join("host-key.pem");
    let cert_pem = fs::read_to_string(&cert_path)
        .with_context(|| format!("read {}", cert_path.display()))?;
    let key_pem = fs::read_to_string(&key_path)
        .with_context(|| format!("read {}", key_path.display()))?;

    let mut reader = std::io::Cursor::new(cert_pem.as_bytes());
    let cert_der = rustls_pemfile::certs(&mut reader)
        .next()
        .ok_or_else(|| anyhow!("No certificate found in {}", cert_path.display()))?
        .context("parse host.pem certificate")?;
    let cert_b64 = BASE64_STANDARD.encode(cert_der.as_ref());

    let private_key = RsaPrivateKey::from_pkcs8_pem(&key_pem)
        .or_else(|_| RsaPrivateKey::from_pkcs1_pem(&key_pem))
        .with_context(|| format!("parse RSA private key from {}", key_path.display()))?;

    Ok((cert_b64, private_key))
}

/// Parses an HTTP `Date` header (IMF-fixdate, e.g. `Fri, 18 Dec 2026 16:37:42 GMT`)
/// into Unix epoch seconds so offer freshness checks stay accurate even if the Host's
/// local Windows clock has drifted.
pub(crate) fn parse_http_date_unix(value: &str) -> Option<i64> {
    let parts: Vec<&str> = value.split_whitespace().collect();
    if parts.len() != 6 || parts[5] != "GMT" {
        return None;
    }
    let day: i64 = parts[1].parse().ok()?;
    let month: i64 = match parts[2] {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts[3].parse().ok()?;
    let mut hms = parts[4].split(':');
    let hour: i64 = hms.next()?.parse().ok()?;
    let min: i64 = hms.next()?.parse().ok()?;
    let sec: i64 = hms.next()?.parse().ok()?;
    if hms.next().is_some()
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&min)
        || !(0..=60).contains(&sec)
    {
        return None;
    }
    // Howard Hinnant's days-from-civil algorithm (1970-01-01 = 0).
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3_600 + min * 60 + sec)
}

/// Validates offer ID (32 ASCII hex chars), timestamp window (`now - 65..=now + 45`),
/// and deduplicates against `seen` keyed by `(service_base, offer.id)` (pruning entries older than `now - 120`).
pub fn accept_offer_metadata(
    service_base: &str,
    offer: &Offer,
    now: i64,
    seen: &mut HashMap<(String, String), i64>,
) -> bool {
    seen.retain(|_, ts| *ts >= now - 120);
    if offer.id.len() != 32 || !offer.id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    if offer.time < now - 65 || offer.time > now + 45 {
        return false;
    }
    let key = (service_base.to_string(), offer.id.clone());
    if seen.contains_key(&key) {
        return false;
    }
    seen.insert(key, now);
    true
}

fn try_offer_fingerprint(cert_b64: &str) -> Option<String> {
    let der = BASE64_STANDARD.decode(cert_b64).ok()?;
    let digest = Sha256::digest(&der);
    Some(digest.iter().map(|b| format!("{b:02X}")).collect())
}

/// Verifies the client's RSA-PKCS1v15-SHA256 signature on `offer`
/// and decrypts `offer.wrapped` via RSA-OAEP-SHA256 using the Host's private key.
pub fn verify_and_unwrap_offer(
    offer: &Offer,
    room: &str,
    host_private_key: &RsaPrivateKey,
) -> Result<Zeroizing<Vec<u8>>> {
    let cert_der = BASE64_STANDARD
        .decode(&offer.cert)
        .context("decode offer.cert base64")?;
    let (_, parsed_cert) = x509_parser::parse_x509_certificate(&cert_der)
        .map_err(|e| anyhow!("parse offer client X.509 certificate: {e}"))?;
    let spki_raw = parsed_cert.tbs_certificate.subject_pki.raw;
    let client_pub = RsaPublicKey::from_public_key_der(spki_raw)
        .or_else(|_| {
            RsaPublicKey::from_pkcs1_der(
                parsed_cert
                    .tbs_certificate
                    .subject_pki
                    .subject_public_key
                    .data
                    .as_ref(),
            )
        })
        .context("extract client RSA public key from offer.cert")?;

    let signed_payload = format!(
        "piulink-punch-v2\n{room}\n{}\n{}\n{}",
        offer.id, offer.time, offer.wrapped
    );
    let sig_bytes = BASE64_STANDARD
        .decode(&offer.signature)
        .context("decode offer.signature base64")?;
    let signature =
        Pkcs1v15Signature::try_from(sig_bytes.as_slice()).context("parse PKCS#1 v1.5 signature")?;
    let verifying_key = VerifyingKey::<Sha256>::new(client_pub);
    verifying_key
        .verify(signed_payload.as_bytes(), &signature)
        .map_err(|_| anyhow!("offer signature verification failed"))?;

    unwrap_offer_secret(&offer.wrapped, host_private_key)
}

/// Decrypts `offer.wrapped` (standard base64) using RSA-OAEP-SHA256 and enforces 32-byte length.
pub fn unwrap_offer_secret(
    wrapped_b64: &str,
    host_private_key: &RsaPrivateKey,
) -> Result<Zeroizing<Vec<u8>>> {
    let ciphertext = BASE64_STANDARD
        .decode(wrapped_b64)
        .context("decode offer.wrapped base64")?;
    let padding = Oaep::new::<Sha256>();
    let secret = Zeroizing::new(
        host_private_key
            .decrypt(padding, &ciphertext)
            .context("RSA-OAEP-SHA256 decrypt offer.wrapped")?,
    );
    if secret.len() != 32 {
        bail!("Unwrapped offer secret must be 32 bytes, got {}", secret.len());
    }
    Ok(secret)
}

/// Builds the JSON line written to `piulink-direct.exe` stdin.
pub fn build_sidecar_start_json(
    service_base: &str,
    offer_id: &str,
    ticket: &str,
    secret: &[u8],
) -> Result<String> {
    if secret.len() != 32 {
        bail!("Transport secret must be 32 bytes");
    }
    let transport_key = URL_SAFE_NO_PAD.encode(secret);
    let payload = DirectSidecarStart {
        role: "host".to_string(),
        client_id: "host".to_string(),
        lease: DirectSidecarLease {
            service_base: service_base.to_string(),
            lease_id: offer_id.to_string(),
            ticket: ticket.to_string(),
            transport_key,
            source_client_id: "source".to_string(),
            host_client_id: "host".to_string(),
        },
        reverse_file_transfer: true,
    };
    serde_json::to_string(&payload).context("serialize piulink-direct start payload")
}

fn format_lan_hints(addresses: &[String]) -> String {
    const MAX_HINTS: usize = 4;
    const MAX_BYTES: usize = 192;
    let mut hints: Vec<&str> = Vec::with_capacity(MAX_HINTS);
    let mut out = String::new();
    for addr in addresses {
        let trimmed = addr.trim();
        if trimmed.is_empty() || hints.contains(&trimmed) {
            continue;
        }
        let extra = if out.is_empty() {
            trimmed.len()
        } else {
            1 + trimmed.len()
        };
        if out.len() + extra > MAX_BYTES {
            continue;
        }
        if !out.is_empty() {
            out.push('~');
        }
        out.push_str(trimmed);
        hints.push(trimmed);
        if hints.len() == MAX_HINTS {
            break;
        }
    }
    out
}

/// Publishes host presence (`POST {serviceBase}v1/publish`) with `Authorization: Bearer {owner}`
/// so `POST {serviceBase}v1/resolve` returns the host's live `hostId` and LAN/Tailscale addresses.
pub fn publish_presence(
    agent: &ureq::Agent,
    service_base: &str,
    owner: &str,
    host_id: uuid::Uuid,
    remote_code: &str,
    host_fingerprint: &str,
    addresses: &[String],
) -> Result<()> {
    let url = format!("{service_base}v1/publish");
    let lan_hints = format_lan_hints(addresses);
    let body = serde_json::json!({
        "hostId": host_id.hyphenated().to_string(),
        "addresses": addresses,
        "remoteCode": remote_code,
        "hostKey": host_fingerprint,
        "lanHints": lan_hints,
    });
    let response = agent
        .post(&url)
        .header("Authorization", &format!("Bearer {owner}"))
        .send_json(&body)
        .with_context(|| format!("POST {url}"))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        bail!("Rendezvous v1/publish returned HTTP {status}");
    }
    Ok(())
}

/// Actively revokes a previously published invite room (`POST {serviceBase}v1/revoke`)
/// using a short-timeout proxy-bypassing agent so the old room and remote code are
/// removed immediately instead of lingering until lease expiry.
pub fn revoke_presence(service_base: &str, owner: &str, host_id: uuid::Uuid) -> Result<()> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(REVOKE_TIMEOUT))
        .max_redirects(0)
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .new_agent();
    revoke_presence_with_agent(&agent, service_base, owner, host_id)
}

pub fn revoke_presence_with_agent(
    agent: &ureq::Agent,
    service_base: &str,
    owner: &str,
    host_id: uuid::Uuid,
) -> Result<()> {
    let url = format!("{service_base}v1/revoke");
    let body = serde_json::json!({
        "hostId": host_id.hyphenated().to_string(),
    });
    let response = agent
        .post(&url)
        .header("Authorization", &format!("Bearer {owner}"))
        .send_json(&body)
        .with_context(|| format!("POST {url}"))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        bail!("Rendezvous v1/revoke returned HTTP {status}");
    }
    Ok(())
}

/// Fires best-effort `POST {serviceBase}v1/revoke` calls in a detached background thread
/// for all specified rendezvous servers so callers (such as invite rotation/disable or
/// supervisor reconciliation) never block on network I/O.
pub fn spawn_revoke_presence_on_servers(
    servers: Vec<String>,
    owner: String,
    host_id: uuid::Uuid,
) {
    if servers.is_empty() || owner.is_empty() {
        return;
    }
    let _ = thread::Builder::new()
        .name("piulink-direct-revoke".to_string())
        .spawn(move || {
            for server in servers {
                if let Err(err) = revoke_presence(&server, &owner, host_id) {
                    eprintln!(
                        "[piulink-host] direct invite revoke_presence failed for {server}: {err}"
                    );
                }
            }
        });
}

struct ServerWorker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

fn reconcile_server_list_named(
    current: &mut HashMap<String, ServerWorker>,
    desired: &[String],
) -> (Vec<String>, Vec<(String, ServerWorker)>) {
    let desired_set: HashSet<&str> = desired.iter().map(String::as_str).collect();
    let removed_keys: Vec<String> = current
        .keys()
        .filter(|k| !desired_set.contains(k.as_str()))
        .cloned()
        .collect();
    let mut stopped = Vec::with_capacity(removed_keys.len());
    for key in removed_keys {
        if let Some(worker) = current.remove(&key) {
            worker.stop.store(true, Ordering::SeqCst);
            stopped.push((key, worker));
        }
    }
    let to_spawn: Vec<String> = desired
        .iter()
        .filter(|base| !current.contains_key(*base))
        .cloned()
        .collect();
    (to_spawn, stopped)
}

#[cfg(test)]
fn reconcile_server_list(
    current: &mut HashMap<String, ServerWorker>,
    desired: &[String],
) -> (Vec<String>, Vec<ServerWorker>) {
    let (to_spawn, stopped) = reconcile_server_list_named(current, desired);
    (to_spawn, stopped.into_iter().map(|(_, w)| w).collect())
}

fn reap_finished_workers(stopping: &mut Vec<(String, ServerWorker)>) {
    let mut remaining = Vec::with_capacity(stopping.len());
    for (base, mut worker) in stopping.drain(..) {
        match worker.handle.take() {
            Some(handle) if handle.is_finished() => {
                let _ = handle.join();
            }
            Some(handle) => {
                worker.handle = Some(handle);
                remaining.push((base, worker));
            }
            None => {}
        }
    }
    *stopping = remaining;
}

fn run_supervisor_loop(
    authority: Arc<Mutex<DeviceAccessAuthority>>,
    root_dir: PathBuf,
    direct_exe: PathBuf,
    global_stop: Arc<AtomicBool>,
) {
    let running: Arc<Mutex<Vec<ActivePunch>>> = Arc::new(Mutex::new(Vec::new()));
    let seen: Arc<Mutex<HashMap<(String, String), i64>>> = Arc::new(Mutex::new(HashMap::new()));
    let mut workers: HashMap<String, ServerWorker> = HashMap::new();
    let mut stopping_workers: Vec<(String, ServerWorker)> = Vec::new();
    let config = HostConfig::new(root_dir.clone());
    let mut last_active_invite: Option<(String, uuid::Uuid, Vec<String>)> = None;

    if !direct_exe.is_file() {
        eprintln!(
            "[piulink-host] ERROR: P2P direct tunnel sidecar missing at {} (may have been quarantined by antivirus such as 360/Defender; P2P hole-punching will fail until restored via installer /repair)",
            direct_exe.display()
        );
    }

    while !global_stop.load(Ordering::Relaxed) {
        let public_enabled = config.load_preferences().public_enabled;
        let (desired_servers, active_invite) = {
            let mut guard = authority.lock().unwrap_or_else(|e| e.into_inner());
            guard.reload_from_disk();
            let servers = guard.rendezvous_servers();
            let active = if public_enabled && guard.invite_enabled() && guard.has_any_password() {
                guard
                    .invite_owner_token()
                    .map(|owner| (owner.to_string(), guard.host_id()))
            } else {
                None
            };
            (if public_enabled { servers } else { Vec::new() }, active)
        };

        match active_invite {
            None => {
                if let Some((old_owner, old_host_id, old_servers)) = last_active_invite.take() {
                    spawn_revoke_presence_on_servers(old_servers, old_owner, old_host_id);
                }
                let mut slots = running.lock().unwrap_or_else(|e| e.into_inner());
                for slot in slots.iter() {
                    slot.cancel_and_kill_sync();
                }
                slots.clear();
            }
            Some((cur_owner, cur_host_id)) => {
                if let Some((old_owner, old_host_id, old_servers)) = &last_active_invite {
                    if *old_owner != cur_owner || *old_host_id != cur_host_id {
                        spawn_revoke_presence_on_servers(
                            old_servers.clone(),
                            old_owner.clone(),
                            *old_host_id,
                        );
                    } else {
                        let removed: Vec<String> = old_servers
                            .iter()
                            .filter(|s| !desired_servers.contains(*s))
                            .cloned()
                            .collect();
                        if !removed.is_empty() {
                            spawn_revoke_presence_on_servers(
                                removed,
                                old_owner.clone(),
                                *old_host_id,
                            );
                        }
                    }
                }
                last_active_invite = Some((cur_owner, cur_host_id, desired_servers.clone()));
                let mut slots = running.lock().unwrap_or_else(|e| e.into_inner());
                prune_slots(&mut slots);
            }
        }

        reap_finished_workers(&mut stopping_workers);
        let (to_spawn, stopped) = reconcile_server_list_named(&mut workers, &desired_servers);
        stopping_workers.extend(stopped);
        for service_base in to_spawn {
            // Join any previously stopped worker for the same URL before spawning its replacement.
            let mut still_stopping = Vec::with_capacity(stopping_workers.len());
            for (stopped_base, mut stopped_worker) in stopping_workers.drain(..) {
                if stopped_base == service_base {
                    if let Some(handle) = stopped_worker.handle.take() {
                        let _ = handle.join();
                    }
                } else {
                    still_stopping.push((stopped_base, stopped_worker));
                }
            }
            stopping_workers = still_stopping;

            let worker_stop = Arc::new(AtomicBool::new(false));
            let worker_stop_bg = worker_stop.clone();
            let global_stop_bg = global_stop.clone();
            let authority_bg = authority.clone();
            let root_dir_bg = root_dir.clone();
            let direct_exe_bg = direct_exe.clone();
            let running_bg = running.clone();
            let seen_bg = seen.clone();
            let base_bg = service_base.clone();

            let handle = thread::Builder::new()
                .name("piulink-direct-invite-worker".to_string())
                .spawn(move || {
                    run_server_worker(
                        base_bg,
                        authority_bg,
                        root_dir_bg,
                        direct_exe_bg,
                        running_bg,
                        seen_bg,
                        global_stop_bg,
                        worker_stop_bg,
                    );
                })
                .ok();
            workers.insert(
                service_base,
                ServerWorker {
                    stop: worker_stop,
                    handle,
                },
            );
        }

        sleep_interruptible(Duration::from_secs(2), &global_stop);
    }

    for (_, worker) in &workers {
        worker.stop.store(true, Ordering::SeqCst);
    }
    {
        let mut slots = running.lock().unwrap_or_else(|e| e.into_inner());
        for slot in slots.iter() {
            slot.cancel_and_kill();
        }
        slots.clear();
    }
    for (_, mut worker) in workers {
        if let Some(handle) = worker.handle.take() {
            let _ = handle.join();
        }
    }
    for (_, mut worker) in stopping_workers {
        if let Some(handle) = worker.handle.take() {
            let _ = handle.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_server_worker(
    service_base: String,
    authority: Arc<Mutex<DeviceAccessAuthority>>,
    root_dir: PathBuf,
    direct_exe: PathBuf,
    running: Arc<Mutex<Vec<ActivePunch>>>,
    seen: Arc<Mutex<HashMap<(String, String), i64>>>,
    global_stop: Arc<AtomicBool>,
    worker_stop: Arc<AtomicBool>,
) {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(35)))
        .max_redirects(0)
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .new_agent();

    let host_config = HostConfig::new(root_dir.clone());
    let mut last_publish: Option<(Instant, String, uuid::Uuid, String, Vec<String>)> = None;
    let mut publish_failures: u32 = 0;
    let mut next_publish_retry: Option<Instant> = None;
    let mut last_publish_log: Option<Instant> = None;
    let mut poll_failures: u32 = 0;
    let mut last_poll_log: Option<Instant> = None;

    while !global_stop.load(Ordering::Relaxed) && !worker_stop.load(Ordering::Relaxed) {
        let (invite_enabled, has_password, has_any_password, owner_opt, host_id, remote_code, host_fingerprint) = {
            let guard = authority.lock().unwrap_or_else(|e| e.into_inner());
            (
                guard.invite_enabled(),
                guard.has_password(),
                guard.has_any_password(),
                guard.invite_owner_token().map(str::to_string),
                guard.host_id(),
                guard.remote_code(),
                guard.host_fingerprint().to_string(),
            )
        };

        let Some(owner) = owner_opt.filter(|_| {
            invite_enabled && (has_password || has_any_password) && host_config.load_preferences().public_enabled
        }) else {
            if let Some((_, prev_owner, prev_id, _, _)) = last_publish.take() {
                if let Err(err) = revoke_presence(&service_base, &prev_owner, prev_id) {
                    eprintln!(
                        "[piulink-host] direct invite revoke_presence failed for {service_base}: {err}"
                    );
                }
            }
            publish_failures = 0;
            next_publish_retry = None;
            sleep_interruptible_dual(Duration::from_secs(1), &global_stop, &worker_stop);
            continue;
        };

        if let Some((_, ref prev_owner, prev_id, _, _)) = last_publish {
            if prev_owner != &owner || prev_id != host_id {
                if let Err(err) = revoke_presence(&service_base, prev_owner, prev_id) {
                    eprintln!(
                        "[piulink-host] direct invite revoke_presence on rotation failed for {service_base}: {err}"
                    );
                }
                last_publish = None;
                publish_failures = 0;
                next_publish_retry = None;
            }
        }

        // Publish/renew presence on `v1/publish` so clients calling `v1/resolve` find us immediately.
        let addresses = detect_lan_ipv4();
        let need_publish = match &last_publish {
            None => true,
            Some((when, prev_owner, prev_id, prev_fp, prev_addrs)) => {
                when.elapsed() >= PRESENCE_RENEW_INTERVAL
                    || prev_owner != &owner
                    || *prev_id != host_id
                    || prev_fp != &host_fingerprint
                    || prev_addrs != &addresses
            }
        };
        if need_publish && next_publish_retry.is_none_or(|deadline| Instant::now() >= deadline) {
            match publish_presence(
                &agent,
                &service_base,
                &owner,
                host_id,
                &remote_code,
                &host_fingerprint,
                &addresses,
            ) {
                Ok(()) => {
                    last_publish = Some((
                        Instant::now(),
                        owner.clone(),
                        host_id,
                        host_fingerprint.clone(),
                        addresses,
                    ));
                    publish_failures = 0;
                    next_publish_retry = None;
                    last_publish_log = None;
                }
                Err(err) => {
                    let idx = (publish_failures as usize).min(PUBLISH_BACKOFF_SECS.len() - 1);
                    let delay = Duration::from_secs(PUBLISH_BACKOFF_SECS[idx]);
                    publish_failures = publish_failures.saturating_add(1);
                    let now = Instant::now();
                    next_publish_retry = Some(now + delay);
                    if last_publish_log.is_none_or(|prev| now.duration_since(prev) >= ERROR_LOG_THROTTLE) {
                        last_publish_log = Some(now);
                        eprintln!(
                            "[piulink-host] direct invite publish_presence failed for {service_base} (streak={publish_failures}, retry in {}s): {err}",
                            delay.as_secs()
                        );
                    }
                }
            }
        }

        let public_enabled = host_config.load_preferences().public_enabled;

        let (cert_b64, private_key) = match load_host_rsa_identity(&root_dir) {
            Ok(id) => id,
            Err(_) => {
                sleep_interruptible_dual(Duration::from_secs(2), &global_stop, &worker_stop);
                continue;
            }
        };

        let at_capacity = {
            let mut slots = running.lock().unwrap_or_else(|e| e.into_inner());
            prune_slots(&mut slots);
            slots.len() >= MAX_CONCURRENT_PUNCHES
        };
        let url = format!("{service_base}v2/host");
        let body = serde_json::json!({
            "hostId": host_id.to_string(),
            "cert": cert_b64,
        });

        let mut req = agent
            .post(&url)
            .header("Authorization", &format!("Bearer {owner}"))
            .header(
                "X-PiuLink-Public-Direct",
                if public_enabled { "enabled" } else { "disabled" },
            );
        if at_capacity {
            req = req.header("X-PiuLink-Host-Busy", "1");
        } else {
            req = req.header("Prefer", "wait=25");
        }

        let mut waited = false;
        let poll_started = Instant::now();
        match req.send_json(&body) {
            Ok(mut response) => {
                if global_stop.load(Ordering::Relaxed) || worker_stop.load(Ordering::Relaxed) {
                    break;
                }
                let status = response.status().as_u16();
                let is_success = (200..300).contains(&status);
                waited = !at_capacity
                    && is_success
                    && response
                        .headers()
                        .get("Preference-Applied")
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|v| v.contains("wait="))
                    && poll_started.elapsed() >= Duration::from_secs(2);

                let server_now = response
                    .headers()
                    .get("Date")
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_http_date_unix);

                if is_success {
                    poll_failures = 0;
                    last_poll_log = None;
                }
                if status == 200 && !at_capacity {
                    if let Ok(pending) = response.body_mut().read_json::<PendingOffer>() {
                        if global_stop.load(Ordering::Relaxed)
                            || worker_stop.load(Ordering::Relaxed)
                        {
                            break;
                        }
                        // A long poll can outlive the invitation that authenticated it.
                        {
                            let current = authority.lock().unwrap_or_else(|e| e.into_inner());
                            if !host_config.load_preferences().public_enabled
                                || !current.invite_enabled()
                                || current.host_id() != host_id
                                || current.invite_owner_token() != Some(owner.as_str())
                                || !current.has_any_password()
                            {
                                continue;
                            }
                        }
                        let now = server_now.unwrap_or_else(unix_now_secs);
                        let accepted = {
                            let mut seen_guard = seen.lock().unwrap_or_else(|e| e.into_inner());
                            accept_offer_metadata(
                                &service_base,
                                &pending.offer,
                                now,
                                &mut seen_guard,
                            )
                        };
                        if accepted {
                            let room = compute_invite_room(&owner, host_id);
                            let secret = match verify_and_unwrap_offer(
                                &pending.offer,
                                &room,
                                &private_key,
                            ) {
                                Ok(s) => s,
                                Err(err) => {
                                    eprintln!("P2P offer rejected: {err}");
                                    continue;
                                }
                            };
                            let offer_fp = try_offer_fingerprint(&pending.offer.cert);
                            let mut slots = running.lock().unwrap_or_else(|e| e.into_inner());
                            prune_slots(&mut slots);
                            if let Some(ref fp) = offer_fp {
                                let reclaimed = reclaim_same_cert_slots(&mut slots, fp);
                                if reclaimed > 0 {
                                    eprintln!(
                                        "[piulink-host] reclaimed {reclaimed} stale P2P slot(s) for same client cert before offer {}",
                                        pending.offer.id
                                    );
                                }
                            }
                            if slots.len() >= MAX_CONCURRENT_PUNCHES {
                                continue;
                            }
                            let slot = ActivePunch::new(service_base.clone(), offer_fp);
                            let slot_cancel = slot.cancel.clone();
                            let slot_ready = slot.ready.clone();
                            let slot_done = slot.done.clone();
                            let slot_child = slot.child.clone();
                            let exe_clone = direct_exe.clone();
                            let service_base_clone = service_base.clone();
                            let stop_clone = global_stop.clone();
                            let worker_stop_clone = worker_stop.clone();

                            let spawned = thread::Builder::new()
                                .name("piulink-direct-slot".to_string())
                                .spawn(move || {
                                    serve_offer(
                                        pending,
                                        secret,
                                        &service_base_clone,
                                        public_enabled,
                                        &exe_clone,
                                        &slot_cancel,
                                        &stop_clone,
                                        &worker_stop_clone,
                                        &slot_ready,
                                        &slot_child,
                                    );
                                    slot_done.store(true, Ordering::Release);
                                });
                            if spawned.is_ok() {
                                slots.push(slot);
                            }
                        }
                    }
                } else if !is_success {
                    poll_failures = poll_failures.saturating_add(1);
                    let now = Instant::now();
                    if last_poll_log.is_none_or(|prev| now.duration_since(prev) >= ERROR_LOG_THROTTLE) {
                        last_poll_log = Some(now);
                        eprintln!(
                            "[piulink-host] direct invite poll {url} returned HTTP {status} (streak={poll_failures})"
                        );
                    }
                    sleep_interruptible_dual(
                        Duration::from_millis(2500),
                        &global_stop,
                        &worker_stop,
                    );
                }
            }
            Err(err) => {
                poll_failures = poll_failures.saturating_add(1);
                let now = Instant::now();
                if last_poll_log.is_none_or(|prev| now.duration_since(prev) >= ERROR_LOG_THROTTLE) {
                    last_poll_log = Some(now);
                    eprintln!(
                        "[piulink-host] direct invite poll {url} failed (streak={poll_failures}): {err}"
                    );
                }
                sleep_interruptible_dual(Duration::from_millis(2500), &global_stop, &worker_stop);
            }
        }

        if at_capacity {
            sleep_interruptible_dual(Duration::from_secs(2), &global_stop, &worker_stop);
        } else if !waited {
            sleep_interruptible_dual(Duration::from_millis(2500), &global_stop, &worker_stop);
        }
    }
}

fn is_reparse_meta(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink() || crate::shared_text::is_reparse_point(&meta))
        .unwrap_or(true)
}

#[cfg(windows)]
fn path_writable_by_untrusted_principal(path: &Path) -> bool {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS, HLOCAL};
    use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{
        CreateWellKnownSid, EqualSid, GetAce, GetAclInformation, WinAuthenticatedUserSid,
        WinBuiltinAdministratorsSid, WinBuiltinUsersSid, WinLocalSystemSid, WinWorldSid,
        ACCESS_ALLOWED_ACE, ACCESS_DENIED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION,
        AclSizeInformation, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, PSID,
    };

    const WRITE_MASK: u32 = 0x4000_0000 // GENERIC_WRITE
        | 0x1000_0000 // GENERIC_ALL
        | 0x0008_0000 // WRITE_OWNER
        | 0x0004_0000 // WRITE_DAC
        | 0x0001_0000 // DELETE
        | 0x0000_0040 // FILE_DELETE_CHILD
        | 0x0000_0002 // FILE_WRITE_DATA / FILE_ADD_FILE
        | 0x0000_0004 // FILE_APPEND_DATA / FILE_ADD_SUBDIRECTORY
        | 0x0000_0100; // FILE_WRITE_ATTRIBUTES
    const READ_EXEC_MASK: u32 =
        0x8000_0000 | 0x2000_0000 | 0x1000_0000 | 0x0000_0001 | 0x0000_0020;
    const INHERIT_ONLY_ACE: u8 = 0x08;

    let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let status = unsafe {
        GetNamedSecurityInfoW(
            w.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    if status != ERROR_SUCCESS {
        return true;
    }
    struct SdGuard(PSECURITY_DESCRIPTOR);
    impl Drop for SdGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { LocalFree(self.0 as HLOCAL) };
            }
        }
    }
    let _sd_guard = SdGuard(sd);
    if dacl.is_null() || owner.is_null() {
        return true;
    }
    let make_well_known_sid = |well_known| -> Option<Vec<u8>> {
        let mut size = 68u32;
        let mut buf = vec![0u8; size as usize];
        if unsafe {
            CreateWellKnownSid(well_known, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
        } != 0
        {
            Some(buf)
        } else {
            None
        }
    };
    let world_sid = make_well_known_sid(WinWorldSid);
    let mut untrusted_sids: Vec<Vec<u8>> = Vec::new();
    if let Some(s) = world_sid.clone() {
        untrusted_sids.push(s);
    }
    for well_known in [WinBuiltinUsersSid, WinAuthenticatedUserSid] {
        if let Some(s) = make_well_known_sid(well_known) {
            untrusted_sids.push(s);
        }
    }
    if untrusted_sids.is_empty() {
        return true;
    }
    if let Some(ref world) = world_sid {
        if unsafe { EqualSid(owner, world.as_ptr().cast_mut().cast()) } != 0 {
            return true;
        }
    }
    let trusted_sids: Vec<Vec<u8>> = [WinLocalSystemSid, WinBuiltinAdministratorsSid]
        .into_iter()
        .filter_map(make_well_known_sid)
        .collect();
    let mut info = ACL_SIZE_INFORMATION::default();
    if unsafe {
        GetAclInformation(
            dacl.cast(),
            (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    } == 0
    {
        return true;
    }
    let mut denied_masks = vec![0u32; untrusted_sids.len()];
    for idx in 0..info.AceCount {
        let mut ace_ptr: *mut c_void = std::ptr::null_mut();
        if unsafe { GetAce(dacl.cast(), idx, &mut ace_ptr) } == 0 || ace_ptr.is_null() {
            continue;
        }
        let header = unsafe { &*ace_ptr.cast::<ACE_HEADER>() };
        if (header.AceFlags & INHERIT_ONLY_ACE) != 0 {
            continue;
        }
        if header.AceType == 0 {
            let ace = unsafe { &*ace_ptr.cast::<ACCESS_ALLOWED_ACE>() };
            if (ace.Mask & WRITE_MASK) == 0 {
                continue;
            }
            let sid_ptr = (&ace.SidStart as *const u32) as PSID;
            for (i, u) in untrusted_sids.iter().enumerate() {
                if unsafe { EqualSid(sid_ptr, u.as_ptr().cast_mut().cast()) } != 0
                    && (ace.Mask & !denied_masks[i] & WRITE_MASK) != 0
                {
                    return true;
                }
            }
        } else if header.AceType == 1 {
            let ace = unsafe { &*ace_ptr.cast::<ACCESS_DENIED_ACE>() };
            let sid_ptr = (&ace.SidStart as *const u32) as PSID;
            if (ace.Mask & READ_EXEC_MASK) != 0
                && trusted_sids
                    .iter()
                    .any(|t| unsafe { EqualSid(sid_ptr, t.as_ptr().cast_mut().cast()) } != 0)
            {
                return true;
            }
            for (i, u) in untrusted_sids.iter().enumerate() {
                if unsafe { EqualSid(sid_ptr, u.as_ptr().cast_mut().cast()) } != 0 {
                    denied_masks[i] |= ace.Mask;
                }
            }
        }
    }
    false
}

fn verify_trusted_sidecar_exe(direct_exe: &Path) -> Result<PathBuf> {
    if !direct_exe.is_file() || is_reparse_meta(direct_exe) {
        anyhow::bail!("sidecar binary missing or reparse point");
    }
    let Some(parent) = direct_exe.parent() else {
        anyhow::bail!("sidecar binary has no parent directory");
    };
    if !parent.is_dir() || is_reparse_meta(parent) {
        anyhow::bail!("sidecar directory missing or reparse point");
    }
    let canon = fs::canonicalize(direct_exe)?;
    #[cfg(windows)]
    {
        if path_writable_by_untrusted_principal(parent)
            || path_writable_by_untrusted_principal(&canon)
        {
            anyhow::bail!("sidecar executable or parent directory writable by untrusted users");
        }
    }
    Ok(canon)
}

#[cfg(windows)]
mod sidecar_job {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    pub(super) struct KillOnCloseJob(HANDLE);
    // Win32 Job Object handles are safe to share across threads for AssignProcessToJobObject.
    unsafe impl Send for KillOnCloseJob {}
    unsafe impl Sync for KillOnCloseJob {}

    impl KillOnCloseJob {
        pub(super) fn create() -> Option<Self> {
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if ok == 0 {
                    CloseHandle(job);
                    return None;
                }
                Some(Self(job))
            }
        }

        pub(super) fn assign(&self, child: &Child) -> bool {
            unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) != 0 }
        }
    }

    impl Drop for KillOnCloseJob {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    static HOST_SIDECAR_JOB: OnceLock<Option<KillOnCloseJob>> = OnceLock::new();

    /// Binds a spawned `piulink-direct.exe` child process to a host-wide Windows
    /// Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` so the OS
    /// automatically reaps orphan tunnel sidecars on crash, force-kill, or restart.
    pub(super) fn assign_child(child: &Child) -> bool {
        let Some(job) = HOST_SIDECAR_JOB.get_or_init(KillOnCloseJob::create).as_ref() else {
            return false;
        };
        job.assign(child)
    }
}

#[allow(clippy::too_many_arguments)]
fn serve_offer(
    pending: PendingOffer,
    secret: Zeroizing<Vec<u8>>,
    service_base: &str,
    public_enabled: bool,
    direct_exe: &Path,
    slot_cancel: &AtomicBool,
    global_stop: &AtomicBool,
    worker_stop: &AtomicBool,
    slot_ready: &AtomicBool,
    slot_child: &Arc<Mutex<Option<Child>>>,
) {
    if !public_enabled
        || slot_cancel.load(Ordering::Relaxed)
        || global_stop.load(Ordering::Relaxed)
        || worker_stop.load(Ordering::Relaxed)
    {
        return;
    }

    let start_json = match build_sidecar_start_json(
        service_base,
        &pending.offer.id,
        &pending.ticket,
        &secret,
    ) {
        Ok(j) => j,
        Err(err) => {
            eprintln!("P2P sidecar payload error: {err}");
            return;
        }
    };
    drop(secret);

    let verified_exe = match verify_trusted_sidecar_exe(direct_exe) {
        Ok(p) => p,
        Err(err) => {
            if !direct_exe.is_file() {
                eprintln!(
                    "[piulink-host] ERROR: P2P direct tunnel sidecar missing at {} (may have been quarantined by antivirus such as 360/Defender; restore via installer /repair): {err}",
                    direct_exe.display()
                );
            } else {
                eprintln!(
                    "P2P direct sidecar verification rejected {}: {err}",
                    direct_exe.display()
                );
            }
            return;
        }
    };
    let mut cmd = Command::new(&verified_exe);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            eprintln!("P2P failed to spawn {}: {err}", direct_exe.display());
            return;
        }
    };

    #[cfg(windows)]
    if !sidecar_job::assign_child(&child) {
        eprintln!(
            "P2P warning: failed to bind sidecar pid={} to kill-on-close Windows Job Object",
            child.id()
        );
    }

    let mut stdin = match child.stdin.take() {
        Some(s) => s,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
    };
    let stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
    };

    {
        let mut guard = slot_child.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(child);
    }

    if writeln!(stdin, "{start_json}").is_err() || stdin.flush().is_err() {
        cleanup_child(slot_child, Some(stdin));
        return;
    }

    // Keep stdin open while `piulink-direct.exe` runs; closing stdin signals cancellation.
    let fingerprint = try_offer_fingerprint(&pending.offer.cert);
    let mut reverse_route = None;
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    while !slot_cancel.load(Ordering::Relaxed)
        && !global_stop.load(Ordering::Relaxed)
        && !worker_stop.load(Ordering::Relaxed)
    {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(ev) = serde_json::from_str::<SidecarEvent>(trimmed) {
                    if ev.kind == "ready" {
                        reverse_route = fingerprint.as_deref().and_then(|fp| ReverseRoute::register(fp, &ev));
                        slot_ready.store(true, Ordering::Release);
                    } else if ev.kind == "error" {
                        if let Some(reason) = ev.reason {
                            eprintln!("P2P sidecar error: {reason}");
                        }
                    }
                }
            }
            Err(_) => break,
        }
    }

    drop(reverse_route);
    cleanup_child(slot_child, Some(stdin));
}

fn cleanup_child(slot_child: &Arc<Mutex<Option<Child>>>, stdin: Option<std::process::ChildStdin>) {
    drop(stdin);
    if let Ok(mut guard) = slot_child.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs1v15::SigningKey;
    use rsa::signature::{SignatureEncoding, Signer};
    use rsa::RsaPublicKey;

    #[test]
    fn rsa_oaep_offer_unwrap_and_sidecar_json_construction() {
        let mut rng = rand::thread_rng();
        let host_priv = RsaPrivateKey::new(&mut rng, 2048).expect("generate host RSA key");
        let host_pub = RsaPublicKey::from(&host_priv);

        let secret = [0x5Au8; 32];
        let wrapped = host_pub
            .encrypt(&mut rng, Oaep::new::<Sha256>(), &secret)
            .expect("RSA-OAEP-SHA256 encrypt");
        let wrapped_b64 = BASE64_STANDARD.encode(&wrapped);

        let unwrapped = unwrap_offer_secret(&wrapped_b64, &host_priv).expect("unwrap secret");
        assert_eq!(&*unwrapped, &secret);

        let json_line = build_sidecar_start_json(
            "https://atipiu.org:8443/piulink/",
            "0123456789abcdef0123456789abcdef",
            "ticket-abc",
            &unwrapped,
        )
        .expect("build sidecar JSON");
        let parsed: serde_json::Value = serde_json::from_str(&json_line).expect("valid JSON");
        assert_eq!(parsed["role"], "host");
        assert_eq!(parsed["clientId"], "host");
        assert_eq!(parsed["reverseFileTransfer"], true);
        assert_eq!(
            parsed["lease"]["serviceBase"],
            "https://atipiu.org:8443/piulink/"
        );
        assert_eq!(
            parsed["lease"]["leaseId"],
            "0123456789abcdef0123456789abcdef"
        );
        assert_eq!(parsed["lease"]["ticket"], "ticket-abc");
        assert_eq!(
            parsed["lease"]["transportKey"],
            URL_SAFE_NO_PAD.encode(secret)
        );
        assert_eq!(parsed["lease"]["sourceClientId"], "source");
        assert_eq!(parsed["lease"]["hostClientId"], "host");
    }

    #[test]
    fn full_offer_signature_verification_and_unwrap() {
        let mut rng = rand::thread_rng();
        let host_priv = RsaPrivateKey::new(&mut rng, 2048).expect("generate host RSA key");
        let host_pub = RsaPublicKey::from(&host_priv);

        let client_priv = RsaPrivateKey::new(&mut rng, 2048).expect("generate client RSA key");
        let client_pkcs8_pem = rsa::pkcs8::EncodePrivateKey::to_pkcs8_pem(
            &client_priv,
            rsa::pkcs8::LineEnding::LF,
        )
        .expect("encode client pkcs8");
        let rcgen_key = rcgen::KeyPair::from_pem(&client_pkcs8_pem).expect("rcgen keypair");
        let params = rcgen::CertificateParams::new(vec!["client".to_string()]).unwrap();
        let client_cert = params.self_signed(&rcgen_key).expect("self-signed client cert");

        let room = "a".repeat(64);
        let offer_id = "0123456789abcdef0123456789abcdef".to_string();
        let offer_time = 1_700_000_000i64;
        let secret = [0xA5u8; 32];
        let wrapped = host_pub
            .encrypt(&mut rng, Oaep::new::<Sha256>(), &secret)
            .expect("encrypt");
        let wrapped_b64 = BASE64_STANDARD.encode(&wrapped);

        let signed_payload =
            format!("piulink-punch-v2\n{room}\n{offer_id}\n{offer_time}\n{wrapped_b64}");
        let signing_key = SigningKey::<Sha256>::new(client_priv);
        let sig = signing_key.sign(signed_payload.as_bytes());
        let sig_b64 = BASE64_STANDARD.encode(sig.to_bytes());

        let offer = Offer {
            id: offer_id,
            time: offer_time,
            cert: BASE64_STANDARD.encode(client_cert.der().as_ref()),
            wrapped: wrapped_b64,
            signature: sig_b64,
        };

        let recovered = verify_and_unwrap_offer(&offer, &room, &host_priv).expect("verify & unwrap");
        assert_eq!(&*recovered, &secret);

        // Tampered room must fail signature check
        assert!(verify_and_unwrap_offer(&offer, &"b".repeat(64), &host_priv).is_err());
    }

    #[test]
    fn offer_metadata_validation_checks_id_window_and_dedup() {
        let mut seen = HashMap::new();
        let now = 1_700_000_100;
        let server_a = "https://a.example:8443/piulink/";
        let server_b = "https://b.example:8443/piulink/";
        let valid = Offer {
            id: "0123456789abcdef0123456789ABCDEF".to_string(),
            time: now,
            cert: String::new(),
            wrapped: String::new(),
            signature: String::new(),
        };
        assert!(accept_offer_metadata(server_a, &valid, now, &mut seen));
        // Duplicate on same server rejected
        assert!(!accept_offer_metadata(server_a, &valid, now, &mut seen));
        // Same offer_id on a different rendezvous server must not collide
        assert!(accept_offer_metadata(server_b, &valid, now, &mut seen));

        // Bad ID length
        let mut bad_id = valid.clone();
        bad_id.id = "1234".to_string();
        assert!(!accept_offer_metadata(server_a, &bad_id, now, &mut seen));

        // Expired timestamp (< now - 65)
        let mut expired = valid.clone();
        expired.id = "fedcba9876543210fedcba9876543210".to_string();
        expired.time = now - 66;
        assert!(!accept_offer_metadata(server_a, &expired, now, &mut seen));

        // Too far in future (> now + 45)
        let mut future = expired.clone();
        future.time = now + 46;
        assert!(!accept_offer_metadata(server_a, &future, now, &mut seen));
    }

    #[test]
    fn reconcile_server_list_stops_removed_and_returns_new_servers() {
        let mut workers: HashMap<String, ServerWorker> = HashMap::new();
        let stop_a = Arc::new(AtomicBool::new(false));
        let stop_b = Arc::new(AtomicBool::new(false));
        workers.insert(
            "https://a.example:8443/piulink/".to_string(),
            ServerWorker {
                stop: stop_a.clone(),
                handle: None,
            },
        );
        workers.insert(
            "https://b.example:8443/piulink/".to_string(),
            ServerWorker {
                stop: stop_b.clone(),
                handle: None,
            },
        );

        let desired = vec![
            "https://b.example:8443/piulink/".to_string(),
            "https://c.example:8443/piulink/".to_string(),
        ];
        let (to_spawn, stopped) = reconcile_server_list(&mut workers, &desired);
        assert_eq!(to_spawn, vec!["https://c.example:8443/piulink/".to_string()]);
        assert_eq!(stopped.len(), 1);
        assert!(stop_a.load(Ordering::SeqCst));
        assert!(!stop_b.load(Ordering::SeqCst));
        assert!(workers.contains_key("https://b.example:8443/piulink/"));
        assert!(!workers.contains_key("https://a.example:8443/piulink/"));
    }

    #[test]
    fn parse_http_date_unix_anchors_offer_window_against_clock_drift() {
        assert_eq!(parse_http_date_unix("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(
            parse_http_date_unix("Fri, 18 Dec 2026 16:37:42 GMT"),
            Some(1_797_611_862)
        );
        assert_eq!(parse_http_date_unix("invalid"), None);
    }

    #[test]
    fn format_lan_hints_checks_length_before_appending_without_slicing_mid_ip() {
        let a = "a".repeat(90);
        let b = "b".repeat(90);
        let c = "192.168.1.100".to_string(); // 13 bytes; 90 + 1 + 90 + 1 + 13 = 195 > 192
        let d = "10.0.0.1".to_string(); // 8 bytes; 90 + 1 + 90 + 1 + 8 = 190 <= 192
        let result = format_lan_hints(&[a.clone(), b.clone(), c, d.clone()]);
        assert_eq!(result, format!("{a}~{b}~{d}"));
        assert!(result.len() <= 192);
    }

    #[test]
    fn revoke_presence_posts_expected_bearer_and_host_id_json() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let owner = "a".repeat(64);
        let host_id = uuid::Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 1024];
            let mut content_length: Option<usize> = None;
            let mut header_end: Option<usize> = None;
            loop {
                let n = stream.read(&mut buf).expect("read request");
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if header_end.is_none() {
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let headers = String::from_utf8_lossy(&raw[..pos]);
                        for line in headers.lines() {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    content_length = v.trim().parse().ok();
                                }
                            }
                        }
                    }
                }
                if let Some(end) = header_end {
                    let needed = content_length.unwrap_or(0);
                    if raw.len() >= end + needed {
                        break;
                    }
                }
            }
            let req = String::from_utf8_lossy(&raw).to_string();
            let _ = stream.write_all(
                b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            req
        });

        let base = format!("http://{addr}/piulink/");
        revoke_presence(&base, &owner, host_id).expect("revoke_presence should succeed on 204");
        let raw_req = server.join().expect("server thread");
        let lower = raw_req.to_ascii_lowercase();
        assert!(raw_req.starts_with("POST /piulink/v1/revoke HTTP/1.1"));
        assert!(lower.contains(&format!("authorization: bearer {owner}")));
        let body_str = raw_req.split("\r\n\r\n").nth(1).unwrap_or("");
        let body: serde_json::Value = serde_json::from_str(body_str).expect("valid JSON body");
        assert_eq!(body, serde_json::json!({ "hostId": "11111111-2222-3333-4444-555555555555" }));
    }

    #[test]
    fn reclaim_same_cert_slots_evicts_ready_and_unready_across_servers() {
        let mut slots = vec![
            ActivePunch::new(
                "https://srv-a.example:8443/piulink/".to_string(),
                Some("AABBCC".to_string()),
            ),
            ActivePunch::new(
                "https://srv-b.example:8443/piulink/".to_string(),
                Some("aabbcc".to_string()),
            ),
            ActivePunch::new(
                "https://srv-a.example:8443/piulink/".to_string(),
                Some("DDEEFF".to_string()),
            ),
        ];
        // Mark the second same-cert slot as already ready; it must still be reclaimed.
        slots[1].ready.store(true, Ordering::Release);
        let cancel_0 = slots[0].cancel.clone();
        let cancel_1 = slots[1].cancel.clone();
        let done_0 = slots[0].done.clone();
        let done_1 = slots[1].done.clone();
        let cancel_2 = slots[2].cancel.clone();

        let reclaimed = reclaim_same_cert_slots(&mut slots, "AABBCC");
        assert_eq!(reclaimed, 2);
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].fingerprint.as_deref(), Some("DDEEFF"));
        assert!(cancel_0.load(Ordering::SeqCst));
        assert!(cancel_1.load(Ordering::SeqCst));
        assert!(done_0.load(Ordering::Acquire));
        assert!(done_1.load(Ordering::Acquire));
        assert!(!cancel_2.load(Ordering::SeqCst));
    }

    #[test]
    fn prune_slots_reclaims_stale_unready_probe_slots_only() {
        let mut stale_unready = ActivePunch::new(
            "https://srv-a.example:8443/piulink/".to_string(),
            Some("1111".to_string()),
        );
        stale_unready.started_at = Instant::now() - UNREADY_SLOT_TIMEOUT - Duration::from_secs(1);
        let stale_cancel = stale_unready.cancel.clone();

        let mut old_ready = ActivePunch::new(
            "https://srv-a.example:8443/piulink/".to_string(),
            Some("2222".to_string()),
        );
        old_ready.started_at = Instant::now() - UNREADY_SLOT_TIMEOUT - Duration::from_secs(60);
        old_ready.ready.store(true, Ordering::Release);

        let fresh_unready = ActivePunch::new(
            "https://srv-a.example:8443/piulink/".to_string(),
            Some("3333".to_string()),
        );

        // A slot in the middle of v3 -> v2 ICE fallback (e.g. 35s elapsed, within the 48s
        // tunnel startup+fallback budget) must NOT be prematurely killed by prune_slots.
        let mut fallback_in_flight = ActivePunch::new(
            "https://srv-a.example:8443/piulink/".to_string(),
            Some("4444".to_string()),
        );
        fallback_in_flight.started_at = Instant::now() - Duration::from_secs(35);
        let fallback_cancel = fallback_in_flight.cancel.clone();

        let mut slots = vec![stale_unready, old_ready, fresh_unready, fallback_in_flight];
        prune_slots(&mut slots);
        assert!(stale_cancel.load(Ordering::SeqCst));
        assert!(!fallback_cancel.load(Ordering::SeqCst));
        assert!(UNREADY_SLOT_TIMEOUT > Duration::from_secs(48));
        assert_eq!(slots.len(), 3);
        assert_eq!(slots[0].fingerprint.as_deref(), Some("2222"));
        assert_eq!(slots[1].fingerprint.as_deref(), Some("3333"));
        assert_eq!(slots[2].fingerprint.as_deref(), Some("4444"));
    }

    #[cfg(windows)]
    #[test]
    fn kill_on_close_job_terminates_assigned_child_on_drop() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let job = sidecar_job::KillOnCloseJob::create().expect("create kill-on-close job object");
        let mut child = Command::new("cmd.exe")
            .args(["/C", "ping -n 30 127.0.0.1 >nul"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("spawn child process");
        assert!(job.assign(&child), "assign child to kill-on-close job");

        // Closing the Job Object handle must immediately terminate the assigned child.
        drop(job);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok(Some(_)) = child.try_wait() {
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("child process was not terminated when kill-on-close Job Object closed");
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}
