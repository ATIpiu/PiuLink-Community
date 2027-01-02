//! Invite link enable/rotate/disable and rendezvous registration payload builder.

use crate::host_state::{now_epoch_secs, HostStateStore};
use anyhow::{bail, Context, Result};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const OFFICIAL_INVITE_SERVICE: &str = "https://47.93.41.226:8443/piulink/";
pub const DEFAULT_INVITE_SERVICES: &[&str] = &[
    "https://47.93.41.226:8443/piulink/",
    "https://atipiu.org:8443/piulink/",
];
pub const INVITE_TTL_SECS: u64 = 90;

pub fn default_invite_services() -> Vec<String> {
    DEFAULT_INVITE_SERVICES
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RendezvousRegistrationPayload {
    pub version: u32,
    pub host_fingerprint: String,
    pub owner_token: String,
    pub service_url: String,
    pub http_port: u16,
    #[serde(default)]
    pub custom_port: Option<u16>,
    pub ttl_secs: u64,
    pub generated_at_epoch_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteStatusReport {
    pub enabled: bool,
    pub allow_public_direct: bool,
    pub service_url: String,
    #[serde(default)]
    pub service_urls: Vec<String>,
    pub link: Option<String>,
    pub http_port: u16,
    #[serde(default)]
    pub custom_port: Option<u16>,
}

/// Normalizes an invite rendezvous service URL (`"official"` maps to `OFFICIAL_INVITE_SERVICE`),
/// aligned with `packages/rendezvous/HostInvite.cs:NormalizeService`.
pub fn normalize_service_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("official") {
        return Ok(OFFICIAL_INVITE_SERVICE.to_string());
    }
    if !trimmed.starts_with("https://") {
        bail!("Invite service URL must use https:// (or 'official').");
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("Invalid invite service URL: contains whitespace or control characters.");
    }
    if trimmed
        .chars()
        .any(|c| matches!(c, '?' | '#' | '&' | '\\' | '@'))
    {
        bail!("Invalid invite service URL: query/fragment/credential delimiters are not permitted.");
    }
    let rest = &trimmed["https://".len()..];
    let (authority, path_rest) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        bail!("Invalid invite service URL authority: {trimmed}");
    }
    let trimmed_path = path_rest.trim_end_matches('/');
    if !matches!(trimmed_path, "" | "/piulink") {
        bail!("Invalid invite service URL path (expected / or /piulink/): {trimmed}");
    }
    Ok(format!("https://{authority}/piulink/"))
}

/// Parses and normalizes one or more rendezvous service URLs separated by newlines,
/// commas, or semicolons. Empty input or `"official"` expands to `DEFAULT_INVITE_SERVICES`.
pub fn normalize_service_urls(raw: &str) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut push_unique = |url: String| {
        if !out.iter().any(|existing| existing.eq_ignore_ascii_case(&url)) {
            out.push(url);
        }
    };

    for token in raw.split(|c| matches!(c, '\n' | '\r' | ',' | ';')) {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.eq_ignore_ascii_case("official") || trimmed.eq_ignore_ascii_case("default") {
            for def in DEFAULT_INVITE_SERVICES {
                push_unique((*def).to_string());
            }
        } else {
            let norm = normalize_service_url(trimmed)?;
            push_unique(norm);
        }
    }

    if out.is_empty() {
        return Ok(default_invite_services());
    }
    Ok(out)
}

/// Normalizes a persisted `service_urls` list with backward-compatible fallback to `service_url`.
pub fn normalize_service_url_list(list: &[String], fallback_single: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push_unique = |url: String| {
        if !out.iter().any(|existing| existing.eq_ignore_ascii_case(&url)) {
            out.push(url);
        }
    };

    for item in list {
        let trimmed = item.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("https://invite.piulink.app/") {
            continue;
        }
        if trimmed.eq_ignore_ascii_case("official") || trimmed.eq_ignore_ascii_case("default") {
            for def in DEFAULT_INVITE_SERVICES {
                push_unique((*def).to_string());
            }
        } else if let Ok(norm) = normalize_service_url(trimmed) {
            push_unique(norm);
        }
    }

    if !out.is_empty() {
        return out;
    }

    let fb = fallback_single.trim();
    if fb.is_empty()
        || fb.eq_ignore_ascii_case("official")
        || fb.eq_ignore_ascii_case("default")
        || fb.eq_ignore_ascii_case("https://invite.piulink.app/")
        || fb.eq_ignore_ascii_case(OFFICIAL_INVITE_SERVICE)
    {
        return default_invite_services();
    }

    match normalize_service_url(fb) {
        Ok(norm) => vec![norm],
        Err(_) => default_invite_services(),
    }
}

pub fn generate_owner_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn encode_lower_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn encode_upper_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02X}");
    }
    out
}

fn decode_hex_bytes(hex: &str) -> Result<Vec<u8>> {
    let s = hex.trim();
    if s.is_empty() || s.len() % 2 != 0 {
        bail!("invalid hex length");
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let bytes = s.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let hi = (pair[0] as char)
            .to_digit(16)
            .ok_or_else(|| anyhow::anyhow!("invalid hex digit"))?;
        let lo = (pair[1] as char)
            .to_digit(16)
            .ok_or_else(|| anyhow::anyhow!("invalid hex digit"))?;
        out.push(((hi << 4) | lo) as u8);
    }
    Ok(out)
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let digest = Sha256::digest(key);
        k_block[..32].copy_from_slice(&digest);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let digest = outer.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Derives the 64-char uppercase hex Device Access invitation secret from `owner_token` and `host_id`,
/// matching `packages/rendezvous/HostInvite.cs:WithDeviceAccess`:
/// `HMAC-SHA256(hex_decode(owner_token), "piulink-device-invite-v1\n{hostId:D}")`.
pub fn compute_invite_access_secret(owner_token: &str, host_id: &str) -> Result<String> {
    let parsed_id = Uuid::parse_str(host_id.trim())
        .with_context(|| format!("invalid UUID host ID for invite secret: {host_id}"))?;
    let host_id_d = parsed_id.hyphenated().to_string();
    let key = decode_hex_bytes(owner_token).context("decode invite owner_token hex")?;
    let message = format!("piulink-device-invite-v1\n{host_id_d}");
    let mac = hmac_sha256(&key, message.as_bytes());
    Ok(encode_upper_hex(&mac))
}

/// Constant-time comparison of a client-supplied invitation secret against the active host invite.
pub fn verify_invite_access_secret(provided: &str, owner_token: &str, host_id: &str) -> bool {
    let provided = provided.trim();
    if provided.len() != 64 || !provided.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let Ok(expected) = compute_invite_access_secret(owner_token, host_id) else {
        return false;
    };
    let a = provided.to_ascii_uppercase();
    let mut diff = 0u8;
    for (x, y) in a.as_bytes().iter().zip(expected.as_bytes().iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Formats an invite link compatible with `packages/rendezvous/HostInvite.cs`:
/// `<serviceBase>join#<sha256_lower_hex("{owner}\n{hostId}")>.<hostId_uuid_D>`.
pub fn format_invite_link(
    host_id: &str,
    owner_token: &str,
    service_url: &str,
) -> Result<String> {
    let parsed_id = Uuid::parse_str(host_id.trim())
        .with_context(|| format!("invalid UUID host ID for invite link: {host_id}"))?;
    let host_id_d = parsed_id.hyphenated().to_string();
    let service_base = normalize_service_url(service_url)?;
    let room_input = format!("{owner_token}\n{host_id_d}");
    let room = encode_lower_hex(&Sha256::digest(room_input.as_bytes()));
    Ok(format!("{service_base}join#{room}.{host_id_d}"))
}

/// Collects up to 4 RFC1918 / CGNAT LAN IPv4 addresses formatted as `~`-delimited
/// `localHints` for the 5th fragment segment of PiuLink `join#` invite links.
pub fn detect_local_ipv4_hints() -> Vec<String> {
    let mut hints = Vec::new();
    for cand in crate::direct_invite::collect_local_candidate_ips() {
        if let Ok(v4) = cand.trim().parse::<std::net::Ipv4Addr>() {
            let o = v4.octets();
            let is_lan_or_cgnat = v4.is_private() || (o[0] == 100 && (64..=127).contains(&o[1]));
            if is_lan_or_cgnat && !crate::direct_invite::is_clash_fake_ipv4(v4) {
                let s = v4.to_string();
                if !hints.contains(&s) {
                    hints.push(s);
                    if hints.len() >= 4 {
                        break;
                    }
                }
            }
        }
    }
    hints
}

/// Formats an invite link with Device Access, `hostKey` SPKI pinning, and explicit `localHints`:
/// `<serviceBase>join#<room>.<hostId>.<hostKey>.<accessSecret>.<localHints>`
pub fn format_invite_link_with_host_key_and_hints(
    host_id: &str,
    owner_token: &str,
    service_url: &str,
    host_key: &str,
    local_hints: &[String],
) -> Result<String> {
    let normalized_key = host_key.trim().to_ascii_uppercase();
    if normalized_key.len() != 64 || !normalized_key.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("invalid hostKey for invite link (expected 64 hex chars)");
    }
    let base = format_invite_link(host_id, owner_token, service_url)?;
    let access_secret = compute_invite_access_secret(owner_token, host_id)?;
    let mut filtered = Vec::new();
    for raw in local_hints {
        let addr = raw.trim();
        let parsed = addr.parse::<std::net::Ipv4Addr>().ok().map(|ip| (ip, ip.to_string()))
            .or_else(|| {
                let socket = addr.parse::<std::net::SocketAddrV4>().ok()?;
                crate::host_state::is_valid_custom_port(socket.port())
                    .then(|| (*socket.ip(), socket.to_string()))
            });
        if let Some((v4, s)) = parsed {
            let o = v4.octets();
            let is_lan_or_cgnat = v4.is_private() || (o[0] == 100 && (64..=127).contains(&o[1]));
            if is_lan_or_cgnat && !crate::direct_invite::is_clash_fake_ipv4(v4) {
                if !filtered.contains(&s) {
                    filtered.push(s);
                    if filtered.len() >= 4 {
                        break;
                    }
                }
            }
        }
    }
    let hints_str = filtered.join("~");
    Ok(format!("{base}.{normalized_key}.{access_secret}.{hints_str}"))
}

/// Formats an invite link with Device Access, `hostKey` SPKI pinning, and live LAN `localHints`:
/// `<serviceBase>join#<room>.<hostId>.<hostKey>.<accessSecret>.<localHints>`
pub fn format_invite_link_with_host_key(
    host_id: &str,
    owner_token: &str,
    service_url: &str,
    host_key: &str,
) -> Result<String> {
    let live_hints = detect_local_ipv4_hints();
    format_invite_link_with_host_key_and_hints(
        host_id,
        owner_token,
        service_url,
        host_key,
        &live_hints,
    )
}

pub struct InviteManager;

impl InviteManager {
    pub fn status(store: &HostStateStore) -> InviteStatusReport {
        let data = store.data();
        let has_password = data.has_any_password();
        let active = has_password
            && data.allow_public_direct
            && data.invite.enabled
            && data.invite.owner_token.is_some();
        let service_urls = data.invite.effective_service_urls();
        let service_url = service_urls
            .first()
            .cloned()
            .unwrap_or_else(|| data.invite.service_url.clone());
        let link = if active {
            data.invite
                .owner_token
                .as_deref()
                .and_then(|owner_token| {
                    format_invite_link_with_host_key_and_hints(
                        &data.host_id,
                        owner_token,
                        &service_url,
                        &data.host_fingerprint,
                        &crate::direct_invite::with_http_port(
                            detect_local_ipv4_hints(), store.running_http_port(),
                        ),
                    )
                    .ok()
                })
                .or_else(|| data.invite.last_link.clone())
        } else {
            None
        };
        InviteStatusReport {
            enabled: active,
            allow_public_direct: has_password && data.allow_public_direct,
            service_url,
            service_urls,
            link,
            http_port: data.configured_http_port(),
            custom_port: data.custom_port,
        }
    }

    pub fn set_services(store: &mut HostStateStore, raw: &str) -> Result<Vec<String>> {
        let normalized = normalize_service_urls(raw)?;
        let primary = normalized[0].clone();
        let host_id = store.host_id().to_string();
        let host_fp = store.host_fingerprint().to_string();
        let regenerated_link = if store.data().invite.enabled {
            if let Some(ref owner_token) = store.data().invite.owner_token {
                Some(format_invite_link_with_host_key(
                    &host_id,
                    owner_token,
                    &primary,
                    &host_fp,
                )?)
            } else {
                None
            }
        } else {
            None
        };
        let inv = &mut store.data_mut().invite;
        inv.service_urls = normalized.clone();
        inv.service_url = primary;
        if let Some(link) = regenerated_link {
            inv.last_link = Some(link);
        }
        store.save()?;
        Ok(normalized)
    }

    pub fn set_service(store: &mut HostStateStore, service: &str) -> Result<String> {
        let urls = Self::set_services(store, service)?;
        Ok(urls[0].clone())
    }

    pub fn enable(store: &mut HostStateStore) -> Result<(String, RendezvousRegistrationPayload)> {
        if !store.data().has_any_password() {
            bail!("Set a host access password before creating an invitation.");
        }
        if !store.data().allow_public_direct {
            bail!("Public direct connections are disabled. Enable public-direct before creating an invitation.");
        }
        let owner_token = store
            .data()
            .invite
            .owner_token
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(generate_owner_token);
        let service_urls = store.data().invite.effective_service_urls();
        let service_url = service_urls[0].clone();
        let http_port = store.data().configured_http_port();
        let custom_port = store.data().custom_port;
        let fp = store.host_fingerprint().to_string();
        let host_id = store.host_id().to_string();
        let hints = crate::direct_invite::with_http_port(detect_local_ipv4_hints(), store.running_http_port());
        let link = format_invite_link_with_host_key_and_hints(
            &host_id, &owner_token, &service_url, &fp, &hints,
        )?;

        let inv = &mut store.data_mut().invite;
        inv.enabled = true;
        inv.service_urls = service_urls;
        inv.service_url = service_url.clone();
        inv.owner_token = Some(owner_token.clone());
        inv.last_link = Some(link.clone());
        store.save()?;

        let payload = RendezvousRegistrationPayload {
            version: 1,
            host_fingerprint: fp,
            owner_token,
            service_url,
            http_port,
            custom_port,
            ttl_secs: INVITE_TTL_SECS,
            generated_at_epoch_secs: now_epoch_secs(),
        };
        Ok((link, payload))
    }

    pub fn rotate(store: &mut HostStateStore) -> Result<(String, RendezvousRegistrationPayload)> {
        if !store.data().has_any_password() {
            bail!("Set a host access password before rotating an invitation.");
        }
        if !store.data().allow_public_direct {
            bail!("Public direct connections are disabled. Enable public-direct before rotating an invitation.");
        }
        store.data_mut().invite.owner_token = Some(generate_owner_token());
        Self::enable(store)
    }

    pub fn disable(store: &mut HostStateStore) -> Result<()> {
        let inv = &mut store.data_mut().invite;
        inv.enabled = false;
        inv.last_link = None;
        // Preserve inv.owner_token so the room persists across disable/enable refreshes;
        // only explicit `rotate()` changes owner_token / room.
        store.save()
    }

    pub fn build_registration_payload(store: &HostStateStore) -> Option<RendezvousRegistrationPayload> {
        let data = store.data();
        if !data.has_any_password() || !data.allow_public_direct || !data.invite.enabled {
            return None;
        }
        let owner_token = data.invite.owner_token.clone()?;
        Some(RendezvousRegistrationPayload {
            version: 1,
            host_fingerprint: data.host_fingerprint.clone(),
            owner_token,
            service_url: data.invite.service_url.clone(),
            http_port: data.configured_http_port(),
            custom_port: data.custom_port,
            ttl_secs: INVITE_TTL_SECS,
            generated_at_epoch_secs: now_epoch_secs(),
        })
    }
}

/// Outcome of a stop-aware startup retry loop.
#[derive(Debug)]
pub enum StartupRetryOutcome<T> {
    Ready(T),
    Stopped,
    Exhausted(anyhow::Error),
}

/// Runs `attempt` up to `max_attempts` times, sleeping up to `retry_delay` between failures while
/// polling `stop` so a shutdown signal immediately aborts startup retries.
pub fn run_startup_retry_loop<T, F>(
    stop: &AtomicBool,
    max_attempts: usize,
    retry_delay: Duration,
    mut attempt: F,
) -> StartupRetryOutcome<T>
where
    F: FnMut(usize) -> Result<T>,
{
    let attempts = max_attempts.max(1);
    let mut last_err = None;
    for idx in 0..attempts {
        if stop.load(Ordering::Acquire) {
            return StartupRetryOutcome::Stopped;
        }
        match attempt(idx) {
            Ok(val) => return StartupRetryOutcome::Ready(val),
            Err(err) => {
                last_err = Some(err);
                if idx + 1 >= attempts {
                    break;
                }
                let deadline = Instant::now() + retry_delay;
                while Instant::now() < deadline {
                    if stop.load(Ordering::Acquire) {
                        return StartupRetryOutcome::Stopped;
                    }
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    std::thread::sleep(remaining.min(Duration::from_millis(10)));
                }
            }
        }
    }
    StartupRetryOutcome::Exhausted(
        last_err.unwrap_or_else(|| anyhow::anyhow!("startup retry loop exhausted")),
    )
}

#[derive(Debug, Default)]
struct InviteRenewalState {
    stopped: bool,
    pending_renewal_scheduled: bool,
    initial_publish_completed: bool,
    renewal_count: usize,
}

/// Coordinates initial invite publication and periodic renewal while guaranteeing that a
/// concurrent shutdown (`stop()`) cancels any pending renewal — even when shutdown races with
/// the initial publish call.
#[derive(Clone)]
pub struct InviteRenewalController {
    stop: Arc<AtomicBool>,
    state: Arc<(Mutex<InviteRenewalState>, Condvar)>,
}

impl InviteRenewalController {
    pub fn new(stop: Arc<AtomicBool>) -> Self {
        Self {
            stop,
            state: Arc::new((Mutex::new(InviteRenewalState::default()), Condvar::new())),
        }
    }

    /// Signals shutdown and cancels any pending or future invite renewal.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let (lock, cv) = &*self.state;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        st.stopped = true;
        st.pending_renewal_scheduled = false;
        cv.notify_all();
    }

    pub fn is_stopped(&self) -> bool {
        if self.stop.load(Ordering::Acquire) {
            return true;
        }
        let (lock, _) = &*self.state;
        lock.lock().unwrap_or_else(|e| e.into_inner()).stopped
    }

    pub fn has_pending_renewal(&self) -> bool {
        let (lock, _) = &*self.state;
        lock.lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_renewal_scheduled
    }

    pub fn renewal_count(&self) -> usize {
        let (lock, _) = &*self.state;
        lock.lock().unwrap_or_else(|e| e.into_inner()).renewal_count
    }

    /// Runs an initial publish and then renews on `renew_interval` until `stop()` is called.
    /// If `stop()` is invoked before or during the initial publish, no renewal is scheduled.
    pub fn run_publish_and_renew<F>(
        &self,
        payload: &RendezvousRegistrationPayload,
        renew_interval: Duration,
        mut publish_fn: F,
    ) -> Result<()>
    where
        F: FnMut(&RendezvousRegistrationPayload) -> Result<()>,
    {
        if self.is_stopped() {
            return Ok(());
        }

        // Initial publish runs outside the mutex so `stop()` can race cleanly without blocking.
        publish_fn(payload)?;

        let (lock, cv) = &*self.state;
        {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.initial_publish_completed = true;
            if st.stopped || self.stop.load(Ordering::Acquire) {
                st.stopped = true;
                st.pending_renewal_scheduled = false;
                return Ok(());
            }
            st.pending_renewal_scheduled = true;
        }

        loop {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            if st.stopped || self.stop.load(Ordering::Acquire) {
                st.pending_renewal_scheduled = false;
                return Ok(());
            }
            let (guard, timeout) = cv
                .wait_timeout(st, renew_interval)
                .unwrap_or_else(|e| e.into_inner());
            st = guard;
            if st.stopped || self.stop.load(Ordering::Acquire) {
                st.pending_renewal_scheduled = false;
                return Ok(());
            }
            if !timeout.timed_out() {
                continue;
            }
            drop(st);

            publish_fn(payload)?;

            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.renewal_count += 1;
            if st.stopped || self.stop.load(Ordering::Acquire) {
                st.pending_renewal_scheduled = false;
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_state::XdgPaths;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn share_and_invite_metadata_include_configured_custom_port() {
        let dir = std::env::temp_dir().join(format!("piulink-invite-port-{}", Uuid::new_v4()));
        let mut store = HostStateStore::open(XdgPaths::from_root(dir.clone())).unwrap();
        // Auto-initialized temp_password allows public direct & invite immediately.
        assert!(store.data().has_any_password());
        assert!(store.data().allow_public_direct);

        // When neither permanent nor temp password is present, public direct & invite are blocked.
        store.data_mut().temp_password = None;
        store.set_access_password_hash(None).unwrap();
        assert!(!store.data().allow_public_direct);
        assert!(store.set_allow_public_direct(true).is_err());
        assert!(InviteManager::enable(&mut store).is_err());
        assert!(InviteManager::rotate(&mut store).is_err());

        store
            .set_access_password_hash(Some(crate::host_state::hash_access_password("Secret123!")))
            .unwrap();
        store.set_allow_public_direct(true).unwrap();

        // Simulate active_port still on default while user configured a custom port.
        store.set_active_port(Some(48989)).unwrap();
        store.set_custom_port(Some(50123)).unwrap();

        let (link1, payload) = InviteManager::enable(&mut store).unwrap();
        assert_eq!(payload.http_port, 50123);
        assert_eq!(payload.custom_port, Some(50123));

        // Disable + re-enable must preserve owner_token / room.
        InviteManager::disable(&mut store).unwrap();
        let (link2, payload2) = InviteManager::enable(&mut store).unwrap();
        assert_eq!(payload2.owner_token, payload.owner_token);
        assert_eq!(link2, link1);

        // Explicit rotate must produce a new owner_token / link.
        let (link3, payload3) = InviteManager::rotate(&mut store).unwrap();
        assert_ne!(payload3.owner_token, payload.owner_token);
        assert_ne!(link3, link1);

        // Secret verification must accept only the exact derived HMAC-SHA256 secret.
        let expected_secret =
            compute_invite_access_secret(&payload3.owner_token, store.host_id()).unwrap();
        assert!(verify_invite_access_secret(
            &expected_secret,
            &payload3.owner_token,
            store.host_id()
        ));
        assert!(!verify_invite_access_secret(
            "not-a-valid-secret",
            &payload3.owner_token,
            store.host_id()
        ));
        assert!(!verify_invite_access_secret(
            &"A".repeat(64),
            &payload3.owner_token,
            store.host_id()
        ));

        let status = InviteManager::status(&store);
        assert_eq!(status.http_port, 50123);
        assert_eq!(status.custom_port, Some(50123));

        let rebuilt = InviteManager::build_registration_payload(&store).unwrap();
        assert_eq!(rebuilt.http_port, 50123);
        assert_eq!(rebuilt.custom_port, Some(50123));

        // Clearing password must automatically disable public_direct and active invite.
        store.set_access_password_hash(None).unwrap();
        assert!(!store.data().allow_public_direct);
        assert!(!InviteManager::status(&store).enabled);
        assert!(InviteManager::build_registration_payload(&store).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_retry_loop_respects_stop_signal_promptly() {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_trigger = stop.clone();
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_ref = attempts.clone();

        let started = Instant::now();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(35));
            stop_trigger.store(true, Ordering::SeqCst);
        });

        let outcome: StartupRetryOutcome<()> =
            run_startup_retry_loop(&stop, 20, Duration::from_secs(5), |_idx| {
                attempts_ref.fetch_add(1, Ordering::SeqCst);
                bail!("transient bind failure")
            });
        handle.join().unwrap();

        assert!(
            matches!(outcome, StartupRetryOutcome::Stopped),
            "stop signal during retry backoff must exit with StartupRetryOutcome::Stopped"
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "retry loop must not sleep through the full backoff once stopped"
        );
    }

    #[test]
    fn shutdown_racing_with_initial_publish_cancels_pending_invite_renewal() {
        let stop = Arc::new(AtomicBool::new(false));
        let controller = InviteRenewalController::new(stop);
        let controller_stopper = controller.clone();
        let publish_calls = Arc::new(AtomicUsize::new(0));
        let publish_calls_ref = publish_calls.clone();

        let payload = RendezvousRegistrationPayload {
            version: 1,
            host_fingerprint: "AB".repeat(32),
            owner_token: "TOK".to_string(),
            service_url: OFFICIAL_INVITE_SERVICE.to_string(),
            http_port: 50123,
            custom_port: Some(50123),
            ttl_secs: INVITE_TTL_SECS,
            generated_at_epoch_secs: 1,
        };

        let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();

        let worker_ctrl = controller.clone();
        let worker = std::thread::spawn(move || {
            worker_ctrl
                .run_publish_and_renew(&payload, Duration::from_millis(20), |_p| {
                    publish_calls_ref.fetch_add(1, Ordering::SeqCst);
                    let _ = entered_tx.send(());
                    let _ = release_rx.recv();
                    Ok(())
                })
                .unwrap();
        });

        // Wait until initial publish is in flight, then trigger shutdown concurrently.
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        controller_stopper.stop();
        release_tx.send(()).unwrap();

        worker.join().unwrap();
        assert_eq!(
            publish_calls.load(Ordering::SeqCst),
            1,
            "no renewal publish may fire after shutdown raced with initial publish"
        );
        assert!(!controller.has_pending_renewal());
        assert_eq!(controller.renewal_count(), 0);
    }

    #[test]
    fn normalize_service_urls_supports_delimiters_official_and_dedup() {
        let defs = normalize_service_urls("official").unwrap();
        assert_eq!(
            defs,
            vec![
                "https://47.93.41.226:8443/piulink/".to_string(),
                "https://atipiu.org:8443/piulink/".to_string(),
            ]
        );
        let empty = normalize_service_urls("  \n , ; ").unwrap();
        assert_eq!(empty, defs);

        let mixed = normalize_service_urls(
            "https://a.example.com:8443/piulink, https://b.example.com:8443;\nhttps://A.EXAMPLE.COM:8443/piulink/",
        )
        .unwrap();
        assert_eq!(
            mixed,
            vec![
                "https://a.example.com:8443/piulink/".to_string(),
                "https://b.example.com:8443/piulink/".to_string(),
            ]
        );
        assert!(normalize_service_urls("http://insecure.example.com/piulink/").is_err());
    }

    #[test]
    fn invite_host_key_matches_stream_host_pem_and_updates_on_rotation() {
        use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
        use base64::Engine as _;

        let dir = std::env::temp_dir().join(format!("piulink-invite-cert-sync-{}", Uuid::new_v4()));
        let paths = XdgPaths::from_root(dir.clone());
        let mut store = HostStateStore::open(paths.clone()).unwrap();
        store
            .set_access_password_hash(Some(crate::host_state::hash_access_password("Secret123!")))
            .unwrap();
        store.set_allow_public_direct(true).unwrap();

        let (link, _) = InviteManager::enable(&mut store).unwrap();
        let frag = link.split_once("join#").unwrap().1;
        let parts: Vec<&str> = frag.splitn(5, '.').collect();
        assert_eq!(parts.len(), 5);
        assert_eq!(parts[2], store.host_fingerprint());

        // Direct invite RSA identity must match the exact same certificate SPKI fingerprint.
        let (cert_b64, _) = crate::direct_invite::load_or_create_direct_rsa_identity(&paths).unwrap();
        let cert_der = BASE64_STANDARD.decode(cert_b64).unwrap();
        let direct_fp = crate::host_state::compute_spki_sha256_fingerprint(&cert_der).unwrap();
        assert_eq!(direct_fp, store.host_fingerprint());

        // Rotate sunshine_dir/host.pem and host-key.pem, then re-open HostStateStore.
        let rotated = crate::host_state::generate_host_tls_identity().unwrap();
        assert_ne!(rotated.fingerprint, direct_fp);
        crate::host_state::write_atomic_private(
            &paths.stream_host_cert_file(),
            rotated.cert_pem.as_bytes(),
        )
        .unwrap();
        crate::host_state::write_atomic_private(
            &paths.stream_host_key_file(),
            rotated.key_pem.as_bytes(),
        )
        .unwrap();

        let reopened = HostStateStore::open(paths.clone()).unwrap();
        assert_eq!(reopened.host_fingerprint(), rotated.fingerprint);
        let status_link = InviteManager::status(&reopened).link.unwrap();
        let rotated_parts: Vec<&str> = status_link
            .split_once("join#")
            .unwrap()
            .1
            .splitn(5, '.')
            .collect();
        assert_eq!(rotated_parts[2], rotated.fingerprint);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invite_link_embeds_filtered_local_ipv4_hints() {
        let host_id = "07e4d4f9-8e17-42bd-8372-d22e753cf3a9";
        let owner = "11".repeat(32);
        let host_key = "AB".repeat(32);
        let hints = vec![
            "192.168.1.30".to_string(),
            "198.18.0.1".to_string(), // Clash fake IP -> filtered out
            "8.8.8.8".to_string(),    // Public IP -> filtered out
            "100.90.1.2".to_string(), // Tailscale/CGNAT -> kept
            "192.168.1.30".to_string(), // Duplicate -> deduplicated
        ];
        let link = format_invite_link_with_host_key_and_hints(
            host_id,
            &owner,
            OFFICIAL_INVITE_SERVICE,
            &host_key,
            &hints,
        )
        .unwrap();
        let frag = link.split_once("join#").unwrap().1;
        let parts: Vec<&str> = frag.splitn(5, '.').collect();
        assert_eq!(parts.len(), 5);
        assert_eq!(parts[1], host_id);
        assert_eq!(parts[2], host_key);
        assert_eq!(parts[4], "192.168.1.30~100.90.1.2");
    }
}
