//! Pure-Rust P2P Direct Invite Rendezvous poller (`POST {serviceBase}v2/host`),
//! presence publisher (`POST {serviceBase}v1/publish`), and `piulink-direct` spawner
//! for PiuLink Linux Host.
//!
//! Protocol parity with `packages/rendezvous/HostInvite.cs`,
//! `packages/rendezvous/InvitePublisher.cs`, and
//! `apps/windows-host/src/PiuLink.Host/Services/DirectInviteHost.cs`.

use crate::host_state::{write_atomic_private, HostStateData, XdgPaths};
use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::{STANDARD as BASE64_STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use rsa::pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey};
use rsa::pkcs1v15::{Signature as Pkcs1v15Signature, VerifyingKey};
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, LineEnding};
use rsa::signature::Verifier;
use rsa::{Oaep, RsaPrivateKey, RsaPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;
use zeroize::Zeroizing;

const MAX_CONCURRENT_PUNCHES: usize = 4;
const PRESENCE_RENEW_INTERVAL: Duration = Duration::from_secs(60);
const REVOKE_TIMEOUT: Duration = Duration::from_secs(5);
const UNREADY_SLOT_TIMEOUT: Duration = Duration::from_secs(20);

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
    pub tcp_ports: Vec<u16>,
    pub udp_ports: Vec<u16>,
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

/// Returns `true` if `v4` falls inside the RFC 2544 benchmark range `198.18.0.0/15`,
/// commonly used as fake-IP TUN addresses by Clash / Mihomo / Surge proxies.
pub fn is_clash_fake_ipv4(v4: Ipv4Addr) -> bool {
    let octets = v4.octets();
    octets[0] == 198 && (octets[1] == 18 || octets[1] == 19)
}

/// Returns `true` if `ip` is a valid host candidate address for Rendezvous `v1/publish`
/// (rejecting loopback, link-local, multicast/reserved, `0.0.0.0/8`, and Clash/TUN `198.18.0.0/15`).
pub fn is_candidate_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_candidate_ipv4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_candidate_ipv4(v4);
            }
            if v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() {
                return false;
            }
            let first = v6.segments()[0];
            // Global unicast (2000::/3) or Unique Local (fc00::/7); reject link-local fe80::/10.
            (first & 0xe000) == 0x2000 || (first & 0xfe00) == 0xfc00
        }
    }
}

fn is_candidate_ipv4(v4: Ipv4Addr) -> bool {
    if v4.is_loopback() || v4.is_link_local() || is_clash_fake_ipv4(v4) {
        return false;
    }
    let octets = v4.octets();
    octets[0] > 0 && octets[0] < 224
}

/// Collects up to 12 deduplicated local candidate IPs suitable for Rendezvous `v1/publish`,
/// filtering out loopback, link-local, multicast, and Clash/TUN `198.18.0.0/15` addresses.
pub fn collect_local_candidate_ips() -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for ip in enumerate_interface_ips() {
        if is_candidate_ip(ip) && seen.insert(ip) {
            out.push(ip.to_string());
            if out.len() >= 12 {
                break;
            }
        }
    }
    out
}

#[cfg(any(unix, test))]
fn is_ppp_iface(name: &str) -> bool {
    name.trim().to_ascii_lowercase().starts_with("ppp")
}

#[cfg(any(unix, test))]
fn is_global_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_multicast()
                || v4.is_unspecified()
                || is_clash_fake_ipv4(v4)
            {
                return false;
            }
            let o = v4.octets();
            // Reject 0.0.0.0/8, CGNAT 100.64.0.0/10, and >= 224.0.0.0
            if o[0] == 0 || o[0] >= 224 || (o[0] == 100 && (o[1] & 0xc0) == 64) {
                return false;
            }
            true
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_global_public_ip(IpAddr::V4(v4));
            }
            if v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() {
                return false;
            }
            let segs = v6.segments();
            // Reject documentation 2001:db8::/32
            if segs[0] == 0x2001 && segs[1] == 0x0db8 {
                return false;
            }
            // Global unicast 2000::/3 (excludes link-local fe80::/10 and ULA fc00::/7)
            (segs[0] & 0xe000) == 0x2000
        }
    }
}

#[cfg(any(unix, test))]
fn is_allowed_host_iface_ip(name: &str, ip: IpAddr) -> bool {
    if is_ppp_iface(name) {
        return is_global_public_ip(ip);
    }
    is_allowed_host_iface(name) && is_candidate_ip(ip)
}

#[cfg(any(unix, test))]
fn is_allowed_host_iface(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "lo" || lower == "lo0" || lower.starts_with("loopback") {
        return false;
    }
    ![
        "docker",
        "br-",
        "veth",
        "virbr",
        "cni",
        "flannel",
        "cali",
        "cilium",
        "podman",
        "lxc",
        "incus",
        "tun",
        "tap",
        "utun",
        "wg",
        "wireguard",
        "zt",
        "zerotier",
        "vmnet",
        "vboxnet",
        "dummy",
        "ppp",
        "ipsec",
        "clash",
        "mihomo",
        "sing-box",
        "singbox",
        "meta",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

#[cfg(any(unix, test))]
fn host_iface_rank(name: &str) -> u8 {
    let lower = name.trim().to_ascii_lowercase();
    if lower.starts_with("eth") || lower.starts_with("en") {
        0
    } else if lower.starts_with("wl") {
        1
    } else if lower.starts_with("tailscale") {
        3
    } else {
        2
    }
}

#[cfg(unix)]
fn enumerate_interface_ips() -> Vec<IpAddr> {
    let mut ranked: Vec<(u8, u8, IpAddr)> = Vec::new();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 || ifap.is_null() {
            return Vec::new();
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            let is_up = (ifa.ifa_flags as i32 & libc::IFF_UP) != 0;
            let is_running = (ifa.ifa_flags as i32 & libc::IFF_RUNNING) != 0;
            let is_loopback = (ifa.ifa_flags as i32 & libc::IFF_LOOPBACK) != 0;
            if is_up && !is_loopback && !ifa.ifa_name.is_null() && !ifa.ifa_addr.is_null() {
                if let Ok(name) = std::ffi::CStr::from_ptr(ifa.ifa_name).to_str() {
                    let sa = std::ptr::read_unaligned(ifa.ifa_addr);
                    let family = sa.sa_family as i32;
                    let maybe_ip = if family == libc::AF_INET {
                        let sin = std::ptr::read_unaligned(ifa.ifa_addr as *const libc::sockaddr_in);
                        let octets = sin.sin_addr.s_addr.to_ne_bytes();
                        Some(IpAddr::V4(Ipv4Addr::from(octets)))
                    } else if family == libc::AF_INET6 {
                        let sin6 = std::ptr::read_unaligned(ifa.ifa_addr as *const libc::sockaddr_in6);
                        if sin6.sin6_scope_id == 0 {
                            Some(IpAddr::V6(std::net::Ipv6Addr::from(
                                sin6.sin6_addr.s6_addr,
                            )))
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some(ip) = maybe_ip {
                        if is_allowed_host_iface_ip(name, ip) {
                            let rank = host_iface_rank(name);
                            let not_running = u8::from(!is_running);
                            ranked.push((not_running, rank, ip));
                        }
                    }
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    ranked.sort_by_key(|&(not_running, rank, _)| (not_running, rank));
    ranked.into_iter().map(|(_, _, ip)| ip).collect()
}

#[cfg(not(unix))]
fn enumerate_interface_ips() -> Vec<IpAddr> {
    // Non-Unix fallback: infer outbound interface IP via unconnected UDP route lookup.
    let mut out = Vec::new();
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(local) = sock.local_addr() {
                out.push(local.ip());
            }
        }
    }
    out
}

/// Resolves the `piulink-direct` sidecar binary path on Linux:
/// 1. In debug builds only: `PIULINK_DIRECT_BIN` environment override (if set and non-empty)
/// 2. Sibling `piulink-direct` next to the current executable
/// 3. `<data_dir>/app/piulink-direct` (standard `install-user.sh` location)
/// 4. Trusted system paths (`/usr/bin/piulink-direct`, `/usr/local/bin/piulink-direct`)
/// Never falls back to an unqualified `PATH` lookup.
pub fn resolve_direct_binary(paths: &XdgPaths) -> PathBuf {
    #[cfg(debug_assertions)]
    if let Ok(override_path) = std::env::var("PIULINK_DIRECT_BIN") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_absolute() {
                return p;
            }
        }
    }
    let bin_name = if cfg!(windows) {
        "piulink-direct.exe"
    } else {
        "piulink-direct"
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(bin_name);
            if sibling.is_file() {
                return sibling;
            }
        }
    }
    let installed = paths.data_dir.join("app").join(bin_name);
    if installed.is_file() {
        return installed;
    }
    for system_dir in ["/usr/bin", "/usr/local/bin"] {
        let candidate = Path::new(system_dir).join(bin_name);
        if candidate.is_file() {
            return candidate;
        }
    }
    installed
}

#[cfg_attr(not(unix), allow(dead_code))]
fn is_trusted_unix_mode(uid: u32, gid: u32, mode: u32, euid: u32, egid: u32) -> bool {
    if uid != 0 && uid != euid {
        return false;
    }
    if (mode & 0o002) != 0 {
        return false;
    }
    if (mode & 0o020) != 0 {
        // Allow group-write only for the current user's own private group (e.g. Ubuntu/Debian umask 0002).
        return uid == euid && gid == egid;
    }
    true
}

/// Verifies that a resolved `piulink-direct` sidecar executable is an absolute path,
/// exists as a regular file, and on Unix is owned by root or the effective UID with
/// no world-writable permissions (and no group-writable permissions outside the caller's
/// own user-private group) on both binary and parent directory.
pub fn verify_trusted_direct_binary(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!(
            "refusing non-absolute direct binary path: {}",
            path.display()
        ));
    }
    let canonical = std::fs::canonicalize(path)
        .map_err(|err| format!("direct binary missing {}: {err}", path.display()))?;
    if !canonical.is_file() {
        return Err(format!(
            "direct binary is not a regular file: {}",
            canonical.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let euid = unsafe { libc::geteuid() };
        let egid = unsafe { libc::getegid() };
        let meta = std::fs::metadata(&canonical)
            .map_err(|err| format!("stat direct binary {}: {err}", canonical.display()))?;
        let uid = meta.uid();
        let gid = meta.gid();
        let mode = meta.mode();
        if !is_trusted_unix_mode(uid, gid, mode, euid, egid) {
            return Err(format!(
                "untrusted direct binary owner/mode uid={uid} gid={gid} mode={mode:o} (expected euid={euid}/root): {}",
                canonical.display()
            ));
        }
        if let Some(parent) = canonical.parent() {
            let pmeta = std::fs::metadata(parent)
                .map_err(|err| format!("stat direct binary dir {}: {err}", parent.display()))?;
            let puid = pmeta.uid();
            let pgid = pmeta.gid();
            let pmode = pmeta.mode();
            if !is_trusted_unix_mode(puid, pgid, pmode, euid, egid) {
                return Err(format!(
                    "untrusted direct binary directory {}: uid={puid} gid={pgid} mode={pmode:o}",
                    parent.display()
                ));
            }
        }
    }
    Ok(canonical)
}

/// Computes the canonical invite room hash (`sha256_lower_hex("{owner}\n{host_id_d}")`),
/// matching `packages/rendezvous/HostInvite.cs:FromOwner`.
pub fn compute_invite_room(owner: &str, host_id: Uuid) -> String {
    let input = format!("{owner}\n{}", host_id.hyphenated());
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Loads an RSA-2048 identity for Direct Invite offer unwrapping:
/// - First checks `paths.stream_host_cert_file()` / `paths.stream_host_key_file()` (`sunshine_dir/host.pem`).
/// - Second checks `paths.host_cert_file()` / `paths.host_key_file()` (if the host key is RSA).
/// - Otherwise loads or generates a dedicated `direct-rsa-cert.pem` / `direct-rsa-key.pem`
///   inside `paths.data_dir` with private permissions (`0600` on Unix).
pub fn load_or_create_direct_rsa_identity(paths: &XdgPaths) -> Result<(String, RsaPrivateKey)> {
    if let Ok(id) = try_load_rsa_pair(
        &paths.stream_host_cert_file(),
        &paths.stream_host_key_file(),
    ) {
        return Ok(id);
    }
    if let Ok(id) = try_load_rsa_pair(&paths.host_cert_file(), &paths.host_key_file()) {
        return Ok(id);
    }
    let rsa_cert_path = paths.data_dir.join("direct-rsa-cert.pem");
    let rsa_key_path = paths.data_dir.join("direct-rsa-key.pem");
    if let Ok(id) = try_load_rsa_pair(&rsa_cert_path, &rsa_key_path) {
        return Ok(id);
    }

    let mut rng = rand::thread_rng();
    let private_key = RsaPrivateKey::new(&mut rng, 2048)
        .context("generate RSA-2048 key for P2P direct invite")?;
    let key_pem = private_key
        .to_pkcs8_pem(LineEnding::LF)
        .context("encode direct RSA private key as PKCS#8 PEM")?;
    let rcgen_key = rcgen::KeyPair::from_pem(&key_pem)
        .context("load direct RSA key into rcgen")?;
    let params = rcgen::CertificateParams::new(vec![
        "localhost".to_string(),
        "piulink-linux-host".to_string(),
    ])
    .context("prepare direct RSA certificate params")?;
    let cert = params
        .self_signed(&rcgen_key)
        .context("self-sign direct RSA certificate")?;
    let cert_pem = cert.pem();
    let cert_b64 = BASE64_STANDARD.encode(cert.der().as_ref());

    write_atomic_private(&rsa_cert_path, cert_pem.as_bytes())?;
    write_atomic_private(&rsa_key_path, key_pem.as_bytes())?;
    Ok((cert_b64, private_key))
}

fn try_load_rsa_pair(cert_path: &Path, key_path: &Path) -> Result<(String, RsaPrivateKey)> {
    let cert_pem = fs::read_to_string(cert_path)
        .with_context(|| format!("read {}", cert_path.display()))?;
    let key_pem = fs::read_to_string(key_path)
        .with_context(|| format!("read {}", key_path.display()))?;

    let mut reader = std::io::Cursor::new(cert_pem.as_bytes());
    let cert_der = rustls_pemfile::certs(&mut reader)
        .next()
        .ok_or_else(|| anyhow!("No certificate found in {}", cert_path.display()))?
        .context("parse certificate PEM")?;
    let cert_b64 = BASE64_STANDARD.encode(cert_der.as_ref());

    let private_key = RsaPrivateKey::from_pkcs8_pem(&key_pem)
        .or_else(|_| RsaPrivateKey::from_pkcs1_pem(&key_pem))
        .with_context(|| format!("parse RSA private key from {}", key_path.display()))?;

    Ok((cert_b64, private_key))
}

/// Parses an HTTP `Date` header (IMF-fixdate, e.g. `Fri, 18 Dec 2026 16:37:42 GMT`)
/// into Unix epoch seconds so offer freshness checks stay accurate even if the Host's
/// local clock has drifted.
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
/// (`piulink-punch-v2\n{room}\n{offer.id}\n{offer.time}\n{offer.wrapped}`)
/// and decrypts `offer.wrapped` via RSA-OAEP-SHA256 using the Host's RSA private key.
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
        bail!(
            "Unwrapped offer secret must be 32 bytes, got {}",
            secret.len()
        );
    }
    Ok(secret)
}

/// Builds the JSON line written to `piulink-direct` stdin.
pub fn build_sidecar_start_json(
    service_base: &str,
    offer_id: &str,
    ticket: &str,
    secret: &[u8],
) -> Result<String> {
    build_sidecar_start_for_port(service_base, offer_id, ticket, secret, crate::host_state::DEFAULT_HTTP_PORT)
}

fn build_sidecar_start_for_port(
    service_base: &str,
    offer_id: &str,
    ticket: &str,
    secret: &[u8],
    http_port: u16,
) -> Result<String> {
    let ports = crate::host_state::DerivedPorts::from_http_port(http_port);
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
        tcp_ports: vec![ports.https, ports.http, ports.rtsp, ports.companion, ports.file_transfer],
        udp_ports: vec![ports.video, ports.control, ports.audio, ports.rtsp],
    };
    serde_json::to_string(&payload).context("serialize piulink-direct start payload")
}

/// Returns `true` if `raw` is a valid LAN hint address (RFC 1918 private IPv4,
/// CGNAT `100.64.0.0/10`, or IPv6 ULA `fc00::/7`), matching `piulink-host-core`
/// and mobile invite parsers. Public IPv4 and global unicast IPv6 (`2000::/3`)
/// are excluded from `lanHints`.
fn is_lan_hint_addr(raw: &str) -> bool {
    if raw.contains('%') {
        return false;
    }
    let ip = match raw.parse::<IpAddr>() {
        Ok(ip) => ip,
        Err(_) => {
            let Ok(sock) = raw.parse::<std::net::SocketAddr>() else {
                return false;
            };
            if !(1024..=65514).contains(&sock.port()) {
                return false;
            }
            sock.ip()
        }
    };
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private() || (o[0] == 100 && (64..=127).contains(&o[1]))
        }
        IpAddr::V6(v6) => {
            v6.to_ipv4_mapped().is_none() && (v6.segments()[0] & 0xfe00) == 0xfc00
        }
    }
}

pub(crate) fn with_http_port(addresses: Vec<String>, port: u16) -> Vec<String> {
    if port == crate::host_state::DEFAULT_HTTP_PORT {
        return addresses;
    }
    addresses.into_iter().filter_map(|addr| {
        let ip = addr.parse::<IpAddr>().ok()?;
        Some(std::net::SocketAddr::new(ip, port).to_string())
    }).collect()
}

/// Builds a `~`-delimited LAN hints string (up to 4 addresses, max 192 bytes)
/// for Rendezvous `v1/publish`, strictly filtered to RFC 1918 private IPv4,
/// CGNAT `100.64.0.0/10`, and IPv6 ULA `fc00::/7`.
pub fn build_lan_hints(addresses: &[String]) -> String {
    let mut hints = String::new();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut count = 0usize;
    for addr in addresses {
        let trimmed = addr.trim();
        if trimmed.is_empty() || !is_lan_hint_addr(trimmed) || !seen.insert(trimmed) {
            continue;
        }
        let extra = if hints.is_empty() {
            trimmed.len()
        } else {
            trimmed.len() + 1
        };
        if hints.len() + extra > 192 {
            break;
        }
        if !hints.is_empty() {
            hints.push('~');
        }
        hints.push_str(trimmed);
        count += 1;
        if count >= 4 {
            break;
        }
    }
    hints
}

/// Publishes host presence (`POST {serviceBase}v1/publish`) with `Authorization: Bearer {owner}`,
/// candidate LAN/public addresses (filtered to exclude Clash/TUN `198.18.0.0/15`),
/// 9-digit `remoteCode`, 64-hex `hostKey`, and `lanHints`.
#[allow(clippy::too_many_arguments)]
pub fn publish_presence(
    agent: &ureq::Agent,
    service_base: &str,
    owner: &str,
    host_id: Uuid,
    addresses: &[String],
    remote_code: &str,
    host_key: &str,
    lan_hints: &str,
) -> Result<()> {
    let url = format!("{service_base}v1/publish");
    let body = serde_json::json!({
        "hostId": host_id.hyphenated().to_string(),
        "addresses": addresses,
        "remoteCode": remote_code,
        "hostKey": host_key,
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
pub fn revoke_presence(service_base: &str, owner: &str, host_id: Uuid) -> Result<()> {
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
    host_id: Uuid,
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

fn spawn_revoke_presence_on_servers(servers: Vec<String>, owner: String, host_id: Uuid) {
    if servers.is_empty() || owner.is_empty() {
        return;
    }
    let _ = thread::Builder::new()
        .name("piulink-linux-direct-revoke".to_string())
        .spawn(move || {
            for server in servers {
                if let Err(err) = revoke_presence(&server, &owner, host_id) {
                    eprintln!("Linux invite presence revoke failed ({server}): {err}");
                }
            }
        });
}

/// Background runner polling the PiuLink Rendezvous service (`POST {serviceBase}v2/host`),
/// renewing presence (`POST {serviceBase}v1/publish`), and spawning `piulink-direct` for
/// incoming P2P punch offers.
pub struct DirectInviteRunner {
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl DirectInviteRunner {
    pub fn spawn(paths: XdgPaths, direct_exe: PathBuf) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let done_bg = done.clone();
        let handle = thread::Builder::new()
            .name("piulink-linux-direct-invite".to_string())
            .spawn(move || {
                run_poll_loop(paths, direct_exe, stop_bg);
                done_bg.store(true, Ordering::Release);
            })
            .ok();
        Self { stop, done, handle }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_millis(350);
        while !self.done.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        if self.done.load(Ordering::Acquire) {
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        } else {
            // Do not block process shutdown on an in-flight 25s long-poll HTTP request.
            let _ = self.handle.take();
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

fn sleep_interruptible_pair(duration: Duration, stop_a: &AtomicBool, stop_b: &AtomicBool) {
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

struct InviteSnapshot {
    http_port: u16,
    has_password: bool,
    public_enabled: bool,
    invite_enabled: bool,
    owner_token: Option<String>,
    host_id: Uuid,
    host_fingerprint: String,
    remote_code: String,
    service_urls: Vec<String>,
}

fn load_invite_snapshot(state_path: &Path) -> Option<InviteSnapshot> {
    let raw = fs::read_to_string(state_path).ok()?;
    let data: HostStateData = serde_json::from_str(&raw).ok()?;
    let host_id = Uuid::parse_str(data.host_id.trim()).ok()?;
    let service_urls = data.invite.effective_service_urls();
    let has_password = data.has_any_password();
    let remote_code = data.remote_code();
    Some(InviteSnapshot {
        http_port: data.active_http_port(),
        has_password,
        public_enabled: data.allow_public_direct,
        invite_enabled: data.invite.enabled,
        owner_token: data.invite.owner_token,
        host_id,
        host_fingerprint: data.host_fingerprint,
        remote_code,
        service_urls,
    })
}

struct ServerWorkerHandle {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl ServerWorkerHandle {
    fn signal_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    fn join(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct CachedDirectRsaIdentity {
    stream_cert_mtime: Option<std::time::SystemTime>,
    stream_key_mtime: Option<std::time::SystemTime>,
    cert_b64: String,
    private_key: RsaPrivateKey,
}

fn file_mtime(path: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

/// Supervisor loop that dynamically reconciles one concurrent worker thread per
/// configured rendezvous server in `invite.service_urls`.
fn run_poll_loop(paths: XdgPaths, direct_exe: PathBuf, stop: Arc<AtomicBool>) {
    let state_file = paths.host_state_file();
    let shared_running: Arc<Mutex<Vec<ActivePunch>>> = Arc::new(Mutex::new(Vec::new()));
    let shared_seen: Arc<Mutex<HashMap<(String, String), i64>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let shared_identity: Arc<Mutex<Option<CachedDirectRsaIdentity>>> = Arc::new(Mutex::new(None));
    let mut workers: HashMap<String, ServerWorkerHandle> = HashMap::new();
    let mut last_active_invite: Option<(String, Uuid, Vec<String>)> = None;

    while !stop.load(Ordering::Relaxed) {
        if let Ok(mut running) = shared_running.lock() {
            prune_slots(&mut running);
        }

        let desired_urls: Vec<String> = match load_invite_snapshot(&state_file) {
            Some(snap)
                if snap.has_password
                    && snap.public_enabled
                    && snap.invite_enabled
                    && snap.owner_token.is_some() =>
            {
                let cur_owner = snap.owner_token.clone().unwrap_or_default();
                if let Some((old_owner, old_host_id, old_servers)) = &last_active_invite {
                    if *old_owner != cur_owner || *old_host_id != snap.host_id {
                        spawn_revoke_presence_on_servers(
                            old_servers.clone(),
                            old_owner.clone(),
                            *old_host_id,
                        );
                    } else {
                        let removed: Vec<String> = old_servers
                            .iter()
                            .filter(|s| !snap.service_urls.contains(*s))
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
                last_active_invite = Some((cur_owner, snap.host_id, snap.service_urls.clone()));
                snap.service_urls
            }
            _ => {
                if let Some((old_owner, old_host_id, old_servers)) = last_active_invite.take() {
                    spawn_revoke_presence_on_servers(old_servers, old_owner, old_host_id);
                }
                // No password configured, invite disabled, or public-direct turned off:
                // cancel active slots and stop all server workers.
                if let Ok(mut running) = shared_running.lock() {
                    for slot in running.iter() {
                        slot.cancel_and_kill_sync();
                    }
                    running.clear();
                }
                Vec::new()
            }
        };

        let desired_set: HashSet<String> = desired_urls.iter().cloned().collect();

        // Stop, remove, and cleanly join workers whose server URL is no longer configured/active.
        let removed_urls: Vec<String> = workers
            .keys()
            .filter(|url| !desired_set.contains(*url))
            .cloned()
            .collect();
        let mut stopped_workers = Vec::with_capacity(removed_urls.len());
        for url in removed_urls {
            if let Some(worker) = workers.remove(&url) {
                worker.signal_stop();
                stopped_workers.push(worker);
            }
        }
        for mut worker in stopped_workers {
            worker.join();
        }

        // Spawn one concurrent worker thread for each newly configured server URL.
        for service_base in desired_urls {
            if workers.contains_key(&service_base) {
                continue;
            }
            let worker_stop = Arc::new(AtomicBool::new(false));
            let w_stop = worker_stop.clone();
            let g_stop = stop.clone();
            let w_paths = paths.clone();
            let w_exe = direct_exe.clone();
            let w_running = shared_running.clone();
            let w_seen = shared_seen.clone();
            let w_identity = shared_identity.clone();
            let w_url = service_base.clone();

            let handle = thread::Builder::new()
                .name("piulink-linux-direct-srv".to_string())
                .spawn(move || {
                    run_server_worker(
                        w_url,
                        w_paths,
                        w_exe,
                        g_stop,
                        w_stop,
                        w_running,
                        w_seen,
                        w_identity,
                    );
                })
                .ok();
            workers.insert(
                service_base,
                ServerWorkerHandle {
                    stop: worker_stop,
                    handle,
                },
            );
        }

        sleep_interruptible(Duration::from_secs(1), &stop);
    }

    for worker in workers.values() {
        worker.signal_stop();
    }
    if let Ok(mut running) = shared_running.lock() {
        for slot in running.iter() {
            slot.cancel_and_kill();
        }
        running.clear();
    };
    // Detach workers on shutdown so an in-flight `Prefer: wait=25` HTTP long-poll
    // never stalls SIGTERM shutdown past systemd's TimeoutStopSec.
    workers.clear();
}

#[allow(clippy::too_many_arguments)]
fn run_server_worker(
    service_base: String,
    paths: XdgPaths,
    direct_exe: PathBuf,
    global_stop: Arc<AtomicBool>,
    worker_stop: Arc<AtomicBool>,
    shared_running: Arc<Mutex<Vec<ActivePunch>>>,
    shared_seen: Arc<Mutex<HashMap<(String, String), i64>>>,
    shared_identity: Arc<Mutex<Option<CachedDirectRsaIdentity>>>,
) {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(35)))
        .max_redirects(0)
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .new_agent();

    let state_file = paths.host_state_file();
    let mut last_presence_publish: Option<Instant> = None;
    let mut next_presence_retry: Option<Instant> = None;
    let mut presence_fail_streak: u32 = 0;
    let mut last_owner: Option<(String, Uuid)> = None;

    while !global_stop.load(Ordering::Relaxed) && !worker_stop.load(Ordering::Relaxed) {
        let Some(snap) = load_invite_snapshot(&state_file) else {
            sleep_interruptible_pair(Duration::from_secs(1), &global_stop, &worker_stop);
            continue;
        };

        if !snap.service_urls.iter().any(|u| u == &service_base) {
            if let Some((prev_owner, prev_id)) = last_owner.take() {
                if let Err(err) = revoke_presence(&service_base, &prev_owner, prev_id) {
                    eprintln!("Linux invite presence revoke failed ({service_base}): {err}");
                }
            }
            break;
        }

        let Some(owner) = snap
            .owner_token
            .filter(|_| snap.has_password && snap.public_enabled && snap.invite_enabled)
        else {
            if let Some((prev_owner, prev_id)) = last_owner.take() {
                if let Err(err) = revoke_presence(&service_base, &prev_owner, prev_id) {
                    eprintln!("Linux invite presence revoke failed ({service_base}): {err}");
                }
            }
            break;
        };

        let host_id = snap.host_id;
        let http_port = crate::host_state::read_active_port(&paths).unwrap_or(snap.http_port);
        let public_enabled = snap.public_enabled;

        if last_owner
            .as_ref()
            .is_some_and(|(prev_owner, prev_id)| prev_owner != &owner || *prev_id != host_id)
        {
            if let Some((prev_owner, prev_id)) = last_owner.take() {
                if let Err(err) = revoke_presence(&service_base, &prev_owner, prev_id) {
                    eprintln!(
                        "Linux invite presence revoke on rotation failed ({service_base}): {err}"
                    );
                }
            }
        }
        if last_owner.is_none() {
            last_owner = Some((owner.clone(), host_id));
            last_presence_publish = None;
            next_presence_retry = None;
            presence_fail_streak = 0;
        }

        // Periodic v1/publish presence heartbeat (every 60s on success; exponential backoff on failure).
        let now = Instant::now();
        let should_publish = match next_presence_retry {
            Some(retry_at) => now >= retry_at,
            None => last_presence_publish
                .map(|t| t.elapsed() >= PRESENCE_RENEW_INTERVAL)
                .unwrap_or(true),
        };
        if should_publish {
            let candidates = with_http_port(collect_local_candidate_ips(), http_port);
            let lan_hints = build_lan_hints(&candidates);
            match publish_presence(
                &agent,
                &service_base,
                &owner,
                host_id,
                &candidates,
                &snap.remote_code,
                &snap.host_fingerprint,
                &lan_hints,
            ) {
                Ok(()) => {
                    last_presence_publish = Some(Instant::now());
                    next_presence_retry = None;
                    presence_fail_streak = 0;
                }
                Err(err) => {
                    presence_fail_streak = presence_fail_streak.saturating_add(1);
                    let shift = presence_fail_streak.saturating_sub(1).min(4);
                    let backoff_secs = (5u64 << shift).min(60);
                    next_presence_retry = Some(Instant::now() + Duration::from_secs(backoff_secs));
                    eprintln!(
                        "Linux invite presence publish failed ({service_base}, retry in {backoff_secs}s): {err}"
                    );
                }
            }
        }

        let cur_cert_mtime = file_mtime(&paths.stream_host_cert_file());
        let cur_key_mtime = file_mtime(&paths.stream_host_key_file());
        let identity_opt = {
            let mut guard = shared_identity.lock().unwrap_or_else(|e| e.into_inner());
            let is_fresh = guard.as_ref().is_some_and(|cached| {
                cached.stream_cert_mtime == cur_cert_mtime
                    && cached.stream_key_mtime == cur_key_mtime
            });
            if is_fresh {
                guard
                    .as_ref()
                    .map(|c| (c.cert_b64.clone(), c.private_key.clone()))
            } else {
                match load_or_create_direct_rsa_identity(&paths) {
                    Ok((cert_b64, private_key)) => {
                        *guard = Some(CachedDirectRsaIdentity {
                            stream_cert_mtime: cur_cert_mtime,
                            stream_key_mtime: cur_key_mtime,
                            cert_b64: cert_b64.clone(),
                            private_key: private_key.clone(),
                        });
                        Some((cert_b64, private_key))
                    }
                    Err(err) => {
                        eprintln!("Linux direct invite RSA identity unavailable: {err}");
                        None
                    }
                }
            }
        };
        let Some((cert_b64, private_key)) = identity_opt else {
            sleep_interruptible_pair(Duration::from_secs(2), &global_stop, &worker_stop);
            continue;
        };

        let at_capacity = {
            let mut running = shared_running.lock().unwrap_or_else(|e| e.into_inner());
            prune_slots(&mut running);
            running.len() >= MAX_CONCURRENT_PUNCHES
        };

        let url = format!("{service_base}v2/host");
        let body = serde_json::json!({
            "hostId": host_id.hyphenated().to_string(),
            "cert": cert_b64,
        });

        let mut req = agent
            .post(&url)
            .header("Authorization", &format!("Bearer {owner}"))
            .header(
                "X-PiuLink-Public-Direct",
                if public_enabled {
                    "enabled"
                } else {
                    "disabled"
                },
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

                if status == 200 && !at_capacity {
                    if let Ok(pending) = response.body_mut().read_json::<PendingOffer>() {
                        if global_stop.load(Ordering::Relaxed)
                            || worker_stop.load(Ordering::Relaxed)
                        {
                            break;
                        }
                        let now = server_now.unwrap_or_else(unix_now_secs);
                        let accepted = {
                            let mut seen = shared_seen.lock().unwrap_or_else(|e| e.into_inner());
                            accept_offer_metadata(&service_base, &pending.offer, now, &mut seen)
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
                            let slot = ActivePunch::new(service_base.clone(), offer_fp.clone());
                            let slot_cancel = slot.cancel.clone();
                            let slot_ready = slot.ready.clone();
                            let slot_done = slot.done.clone();
                            let slot_child = slot.child.clone();

                            let pushed = {
                                let mut running =
                                    shared_running.lock().unwrap_or_else(|e| e.into_inner());
                                prune_slots(&mut running);
                                if let Some(ref fp) = offer_fp {
                                    let reclaimed = reclaim_same_cert_slots(&mut running, fp);
                                    if reclaimed > 0 {
                                        eprintln!(
                                            "Linux P2P reclaimed {reclaimed} stale slot(s) for same client cert before offer {}",
                                            pending.offer.id
                                        );
                                    }
                                }
                                if running.len() >= MAX_CONCURRENT_PUNCHES {
                                    false
                                } else {
                                    running.push(slot);
                                    true
                                }
                            };
                            if !pushed {
                                continue;
                            }

                            let exe_clone = direct_exe.clone();
                            let service_base_clone = service_base.clone();
                            let stop_clone = global_stop.clone();
                            let worker_stop_clone = worker_stop.clone();

                            let slot_done_bg = slot_done.clone();
                            let spawned = thread::Builder::new()
                                .name("piulink-linux-direct-slot".to_string())
                                .spawn(move || {
                                    serve_offer(
                                        pending,
                                        secret,
                                        &service_base_clone,
                                        http_port,
                                        public_enabled,
                                        &exe_clone,
                                        &slot_cancel,
                                        &stop_clone,
                                        &worker_stop_clone,
                                        &slot_ready,
                                        &slot_child,
                                    );
                                    slot_done_bg.store(true, Ordering::Release);
                                });
                            if spawned.is_err() {
                                slot_done.store(true, Ordering::Release);
                            }
                        }
                    }
                } else if !is_success {
                    sleep_interruptible_pair(
                        Duration::from_millis(2500),
                        &global_stop,
                        &worker_stop,
                    );
                }
            }
            Err(_) => {
                sleep_interruptible_pair(Duration::from_millis(2500), &global_stop, &worker_stop);
            }
        }

        if at_capacity {
            sleep_interruptible_pair(Duration::from_secs(2), &global_stop, &worker_stop);
        } else if !waited {
            sleep_interruptible_pair(Duration::from_millis(2500), &global_stop, &worker_stop);
        }
    }
}

static MISSING_DIRECT_LOGGED: AtomicBool = AtomicBool::new(false);

#[allow(clippy::too_many_arguments)]
fn serve_offer(
    pending: PendingOffer,
    secret: Zeroizing<Vec<u8>>,
    service_base: &str,
    http_port: u16,
    public_enabled: bool,
    direct_exe: &Path,
    slot_cancel: &Arc<AtomicBool>,
    global_stop: &Arc<AtomicBool>,
    worker_stop: &Arc<AtomicBool>,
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

    if !direct_exe.exists() {
        if !MISSING_DIRECT_LOGGED.swap(true, Ordering::AcqRel) {
            eprintln!(
                "P2P direct sidecar not installed at {}; skipping P2P hole-punching until installed.",
                direct_exe.display()
            );
        }
        return;
    }
    MISSING_DIRECT_LOGGED.store(false, Ordering::Release);

    let verified_exe = match verify_trusted_direct_binary(direct_exe) {
        Ok(p) => p,
        Err(err) => {
            eprintln!("P2P sidecar verification failed: {err}");
            return;
        }
    };

    let start_json = match build_sidecar_start_for_port(
        service_base,
        &pending.offer.id,
        &pending.ticket,
        &secret,
        http_port,
    ) {
        Ok(j) => j,
        Err(err) => {
            eprintln!("P2P sidecar payload error: {err}");
            return;
        }
    };
    drop(secret);

    let stderr_stdio = crate::host_state::open_host_log_append()
        .map(Stdio::from)
        .unwrap_or_else(Stdio::null);
    let mut cmd = Command::new(&verified_exe);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(stderr_stdio);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            eprintln!("P2P failed to spawn {}: {err}", verified_exe.display());
            return;
        }
    };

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

    // Watch stop/cancel flags asynchronously so a hung sidecar without newline output is
    // terminated promptly instead of wedging `read_line()` forever.
    let watcher_done = Arc::new(AtomicBool::new(false));
    let watcher_handle = {
        let watcher_done = Arc::clone(&watcher_done);
        let slot_cancel = Arc::clone(slot_cancel);
        let global_stop = Arc::clone(global_stop);
        let worker_stop = Arc::clone(worker_stop);
        let slot_child = Arc::clone(slot_child);
        thread::Builder::new()
            .name("piulink-direct-cancel-watch".to_string())
            .spawn(move || {
                while !watcher_done.load(Ordering::Acquire) {
                    if slot_cancel.load(Ordering::Relaxed)
                        || global_stop.load(Ordering::Relaxed)
                        || worker_stop.load(Ordering::Relaxed)
                    {
                        cleanup_child(&slot_child, None);
                        break;
                    }
                    thread::sleep(Duration::from_millis(50));
                }
            })
            .ok()
    };

    // Keep stdin open while `piulink-direct` runs; closing stdin signals cancellation.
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
                eprintln!("P2P {trimmed}");
                if let Ok(ev) = serde_json::from_str::<SidecarEvent>(trimmed) {
                    if ev.kind == "ready" {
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

    watcher_done.store(true, Ordering::Release);
    cleanup_child(slot_child, Some(stdin));
    if let Some(handle) = watcher_handle {
        let _ = handle.join();
    }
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
    use std::net::Ipv6Addr;

    #[test]
    fn candidate_ip_filter_rejects_clash_fake_ip_and_non_routable_ranges() {
        // Clash / Mihomo / Surge TUN fake-IP range 198.18.0.0/15 MUST be rejected.
        assert!(is_clash_fake_ipv4(Ipv4Addr::new(198, 18, 0, 1)));
        assert!(is_clash_fake_ipv4(Ipv4Addr::new(198, 19, 255, 254)));
        assert!(!is_clash_fake_ipv4(Ipv4Addr::new(198, 20, 0, 1)));
        assert!(!is_candidate_ip(IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1))));
        assert!(!is_candidate_ip(IpAddr::V4(Ipv4Addr::new(198, 19, 12, 34))));
        assert!(!is_candidate_ip(IpAddr::V6(
            "::ffff:198.18.0.1".parse().unwrap()
        )));

        // Loopback, link-local, multicast, unspecified rejected
        assert!(!is_candidate_ip(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(!is_candidate_ip(IpAddr::V4(Ipv4Addr::new(169, 254, 1, 5))));
        assert!(!is_candidate_ip(IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1))));
        assert!(!is_candidate_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(!is_candidate_ip(IpAddr::V6("fe80::1".parse().unwrap())));

        // Valid LAN, CGNAT/Tailscale, public IPv4, IPv6 ULA/GUA accepted
        assert!(is_candidate_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50))));
        assert!(is_candidate_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))));
        assert!(is_candidate_ip(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 10))));
        assert!(is_candidate_ip(IpAddr::V6("fd00::1".parse().unwrap())));
        assert!(is_candidate_ip(IpAddr::V6("2001:db8::1".parse().unwrap())));
    }

    #[test]
    fn custom_port_matches_invite_hints_and_sidecar_listeners() {
        let addresses = with_http_port(vec!["192.168.1.2".into(), "fd01::1".into()], 50100);
        assert_eq!(build_lan_hints(&addresses), "192.168.1.2:50100~[fd01::1]:50100");
        let raw = build_sidecar_start_for_port("https://example.org", "offer", "ticket", &[0; 32], 50100).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["tcpPorts"], serde_json::json!([50095, 50100, 50121, 48011, 48012]));
        assert_eq!(v["udpPorts"], serde_json::json!([50109, 50110, 50111, 50121]));
    }

    #[test]
    fn build_lan_hints_excludes_public_v4_and_public_v6() {
        let addresses = vec![
            "2408:8207:1234::1".to_string(),
            "114.242.10.20".to_string(),
            "192.168.1.50".to_string(),
            "100.64.0.10".to_string(),
            "fd00::1".to_string(),
            "fe80::1".to_string(),
            "198.18.0.1".to_string(),
            "10.0.0.5".to_string(),
            "172.16.0.1".to_string(),
        ];
        assert_eq!(
            build_lan_hints(&addresses),
            "192.168.1.50~100.64.0.10~fd00::1~10.0.0.5"
        );
    }

    #[test]
    fn rsa_offer_verify_unwrap_and_sidecar_json_roundtrip() {
        let mut rng = rand::thread_rng();
        let host_priv = RsaPrivateKey::new(&mut rng, 2048).expect("generate host RSA key");
        let host_pub = RsaPublicKey::from(&host_priv);

        let client_priv = RsaPrivateKey::new(&mut rng, 2048).expect("generate client RSA key");
        let client_pkcs8_pem = client_priv
            .to_pkcs8_pem(LineEnding::LF)
            .expect("encode client pkcs8");
        let rcgen_key = rcgen::KeyPair::from_pem(&client_pkcs8_pem).expect("rcgen keypair");
        let params = rcgen::CertificateParams::new(vec!["client".to_string()]).unwrap();
        let client_cert = params
            .self_signed(&rcgen_key)
            .expect("self-signed client cert");

        let host_id = Uuid::new_v4();
        let room = compute_invite_room("owner-token-hex", host_id);
        assert_eq!(room.len(), 64);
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
            id: offer_id.clone(),
            time: offer_time,
            cert: BASE64_STANDARD.encode(client_cert.der().as_ref()),
            wrapped: wrapped_b64,
            signature: sig_b64,
        };

        let recovered =
            verify_and_unwrap_offer(&offer, &room, &host_priv).expect("verify & unwrap");
        assert_eq!(&*recovered, &secret);
        assert!(verify_and_unwrap_offer(&offer, &"0".repeat(64), &host_priv).is_err());

        let json_line = build_sidecar_start_json(
            "https://atipiu.org:8443/piulink/",
            &offer_id,
            "ticket-xyz",
            &recovered,
        )
        .expect("build sidecar JSON");
        let parsed: serde_json::Value = serde_json::from_str(&json_line).unwrap();
        assert_eq!(parsed["role"], "host");
        assert_eq!(parsed["clientId"], "host");
        assert_eq!(parsed["reverseFileTransfer"], true);
        assert_eq!(
            parsed["lease"]["serviceBase"],
            "https://atipiu.org:8443/piulink/"
        );
        assert_eq!(parsed["lease"]["leaseId"], offer_id);
        assert_eq!(parsed["lease"]["ticket"], "ticket-xyz");
        assert_eq!(
            parsed["lease"]["transportKey"],
            URL_SAFE_NO_PAD.encode(secret)
        );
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
        assert!(!accept_offer_metadata(server_a, &valid, now, &mut seen));
        assert!(accept_offer_metadata(server_b, &valid, now, &mut seen));

        let mut expired = valid.clone();
        expired.id = "fedcba9876543210fedcba9876543210".to_string();
        expired.time = now - 66;
        assert!(!accept_offer_metadata(server_a, &expired, now, &mut seen));
    }

    #[test]
    fn host_iface_filter_excludes_containers_vpns_and_orders_eth_wifi_ahead_of_tailscale() {
        for excluded in [
            "lo",
            "docker0",
            "br-4a8c1f",
            "veth91ab2c",
            "virbr0",
            "cni0",
            "flannel.1",
            "cali7f8a9b",
            "podman0",
            "tun0",
            "tap0",
            "wg0",
            "zt3j2k4l",
        ] {
            assert!(
                !is_allowed_host_iface(excluded),
                "{excluded} must be excluded from host candidates"
            );
        }
        for allowed in ["eth0", "enp3s0", "eno1", "wlan0", "wlp2s0", "tailscale0"] {
            assert!(is_allowed_host_iface(allowed), "{allowed} must be allowed");
        }
        assert!(host_iface_rank("eth0") < host_iface_rank("wlan0"));
        assert!(host_iface_rank("enp3s0") < host_iface_rank("wlp2s0"));
        assert!(host_iface_rank("wlan0") < host_iface_rank("tailscale0"));

        // P1-7: Linux PPPoE interfaces (ppp*) holding a global public IP must be allowed,
        // while private/CGNAT/Clash ppp* VPN interfaces remain excluded.
        assert!(is_allowed_host_iface_ip(
            "ppp0",
            IpAddr::V4(Ipv4Addr::new(114, 242, 10, 20))
        ));
        assert!(is_allowed_host_iface_ip(
            "ppp1",
            IpAddr::V6("2408:8207:1234::1".parse().unwrap())
        ));
        assert!(!is_allowed_host_iface_ip(
            "ppp0",
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2))
        ));
        assert!(!is_allowed_host_iface_ip(
            "ppp0",
            IpAddr::V4(Ipv4Addr::new(100, 64, 0, 2))
        ));
        assert!(!is_allowed_host_iface_ip(
            "ppp0",
            IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1))
        ));
        assert!(!is_allowed_host_iface_ip(
            "ppp0",
            IpAddr::V6("fd00::1".parse().unwrap())
        ));
        // Non-PPP VPN/container interfaces stay excluded even with a public IP
        assert!(!is_allowed_host_iface_ip(
            "tun0",
            IpAddr::V4(Ipv4Addr::new(114, 242, 10, 20))
        ));
    }

    #[test]
    fn direct_binary_verification_rejects_relative_or_missing_paths() {
        assert!(verify_trusted_direct_binary(Path::new("piulink-direct")).is_err());
        let missing = std::env::temp_dir().join("piulink_missing_direct_bin_12345");
        assert!(verify_trusted_direct_binary(&missing).is_err());
    }

    #[test]
    fn trusted_unix_mode_allows_user_private_group_and_blocks_world_or_foreign_write() {
        // User-owned, private group (Ubuntu/Debian default umask 0002 -> 0775 / 0664)
        assert!(is_trusted_unix_mode(1000, 1000, 0o40775, 1000, 1000));
        assert!(is_trusted_unix_mode(1000, 1000, 0o100755, 1000, 1000));
        // Root-owned non-writable
        assert!(is_trusted_unix_mode(0, 0, 0o40755, 1000, 1000));
        // Reject world-writable even if user-owned
        assert!(!is_trusted_unix_mode(1000, 1000, 0o40777, 1000, 1000));
        // Reject group-writable when group != egid (e.g. root:staff or shared group)
        assert!(!is_trusted_unix_mode(0, 50, 0o40775, 1000, 1000));
        assert!(!is_trusted_unix_mode(1000, 2000, 0o40775, 1000, 1000));
        // Reject foreign owner
        assert!(!is_trusted_unix_mode(2000, 2000, 0o40755, 1000, 1000));
    }

    #[test]
    fn revoke_presence_posts_expected_bearer_and_host_id_json() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let owner = "b".repeat(64);
        let host_id = Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();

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
        assert_eq!(
            body,
            serde_json::json!({ "hostId": "11111111-2222-3333-4444-555555555555" })
        );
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

        let mut slots = vec![stale_unready, old_ready, fresh_unready];
        prune_slots(&mut slots);
        assert!(stale_cancel.load(Ordering::SeqCst));
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[0].fingerprint.as_deref(), Some("2222"));
        assert_eq!(slots[1].fingerprint.as_deref(), Some("3333"));
    }
}
