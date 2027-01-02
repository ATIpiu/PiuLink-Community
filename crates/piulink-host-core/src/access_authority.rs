//! Device access authority: host fingerprint, PIN/password state, invites,
//! owner approvals, and authorized client registry.

use crate::config::atomic_write;
use crate::diagnostics::detect_lan_ipv4;
use crate::shared_text::local_data_dir;
use anyhow::{bail, Result};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use uuid::Uuid;
use zeroize::Zeroizing;

pub const MAX_AUTHORIZED_DEVICES: usize = 128;
pub const PBKDF2_ITERATIONS: u32 = 100_000;
const TEMP_PASSWORD_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
const TEMP_PASSWORD_LEN: usize = 6;
const PASSWORD_RATE_LIMIT_MAX_FAILURES: usize = 12;
const PASSWORD_RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
const PASSWORD_RATE_LIMIT_MAX_PEERS: usize = 1024;

/// Deterministically derives a 9-digit remote control code (`100000000..=999999999`)
/// from a host UUID.
pub fn derive_remote_code(host_id: Uuid) -> String {
    let digest = Sha256::digest(
        format!(
            "piulink-remote-code-v1\n{}",
            host_id.to_string().to_ascii_lowercase()
        )
        .as_bytes(),
    );
    let val = u64::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ]);
    format!("{:09}", 100_000_000u64 + (val % 900_000_000u64))
}

/// Formats a 9-digit remote control code as `"123 456 789"`.
pub fn format_remote_code(code: &str) -> String {
    let digits: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() == 9 {
        format!("{} {} {}", &digits[0..3], &digits[3..6], &digits[6..9])
    } else {
        code.trim().to_string()
    }
}

fn generate_temp_password() -> Zeroizing<String> {
    let mut rng = rand::thread_rng();
    let mut out = String::with_capacity(TEMP_PASSWORD_LEN);
    for _ in 0..TEMP_PASSWORD_LEN {
        let idx = rand::Rng::gen_range(&mut rng, 0..TEMP_PASSWORD_ALPHABET.len());
        out.push(TEMP_PASSWORD_ALPHABET[idx] as char);
    }
    Zeroizing::new(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum TempPasswordRotationMode {
    #[default]
    AfterUse,
    Every5Min,
    Every10Min,
    CustomMinutes,
    Never,
}

impl TempPasswordRotationMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AfterUse => "afterUse",
            Self::Every5Min => "every5Min",
            Self::Every10Min => "every10Min",
            Self::CustomMinutes => "customMinutes",
            Self::Never => "never",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "afteruse" | "after_use" | "once" | "onetime" => Some(Self::AfterUse),
            "every5min" | "every_5_min" | "5m" | "5min" => Some(Self::Every5Min),
            "every10min" | "every_10_min" | "10m" | "10min" => Some(Self::Every10Min),
            "customminutes" | "custom_minutes" | "custom" => Some(Self::CustomMinutes),
            "never" | "manual" | "none" => Some(Self::Never),
            _ => None,
        }
    }

    pub fn interval_secs(self, custom_minutes: u32) -> Option<u64> {
        match self {
            Self::AfterUse | Self::Never => None,
            Self::Every5Min => Some(5 * 60),
            Self::Every10Min => Some(10 * 60),
            Self::CustomMinutes => {
                let mins = custom_minutes.clamp(1, 1440) as u64;
                Some(mins * 60)
            }
        }
    }
}

fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn default_custom_rotation_minutes() -> u32 {
    30
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordMatchKind {
    Permanent,
    Temporary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordVerifyError {
    NotConfigured,
    RateLimited,
    PasswordRejected,
}

impl std::fmt::Display for PasswordVerifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConfigured => f.write_str("No host password is configured."),
            Self::RateLimited => f.write_str(
                "Too many failed password attempts. Please wait 60 seconds and try again.",
            ),
            Self::PasswordRejected => f.write_str("Host password is incorrect."),
        }
    }
}
/// Official PiuLink rendezvous service base (`HostInvite.Base`).
pub const INVITE_SERVICE_BASE: &str = "https://47.93.41.226:8443/piulink/";
/// Default official PiuLink rendezvous servers (used concurrently for publishing & racing).
pub const DEFAULT_RENDEZVOUS_SERVERS: [&str; 2] = [
    "https://47.93.41.226:8443/piulink/",
    "https://atipiu.org:8443/piulink/",
];

pub fn default_rendezvous_servers() -> Vec<String> {
    DEFAULT_RENDEZVOUS_SERVERS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

/// Normalizes a single rendezvous server entry:
/// `https://host[:port]` or `https://host[:port]/piulink[/]` -> `https://host[:port]/piulink/`.
pub fn normalize_rendezvous_server(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let rest = trimmed
        .get(..8)
        .filter(|prefix| prefix.eq_ignore_ascii_case("https://"))
        .map(|_| &trimmed[8..])?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty()
        || !authority.is_ascii()
        || authority.bytes().any(|b| b.is_ascii_whitespace())
        || authority.contains(['?', '#', '\\', '@', '%'])
    {
        return None;
    }
    if let Some(after_open) = authority.strip_prefix('[') {
        let (host, port_rest) = after_open.split_once(']')?;
        if host.is_empty() {
            return None;
        }
        if !port_rest.is_empty() {
            let port_str = port_rest.strip_prefix(':')?;
            let port: u16 = port_str.parse().ok()?;
            if port == 0 {
                return None;
            }
        }
    } else {
        if authority.contains(['[', ']']) {
            return None;
        }
        if let Some((host, port_str)) = authority.split_once(':') {
            if host.is_empty() || port_str.contains(':') {
                return None;
            }
            let port: u16 = port_str.parse().ok()?;
            if port == 0 {
                return None;
            }
        }
    }
    if path.contains(['?', '#']) {
        return None;
    }
    let clean_path = path.trim_end_matches('/');
    if !clean_path.is_empty() && !clean_path.eq_ignore_ascii_case("/piulink") {
        return None;
    }
    Some(format!("https://{}/piulink/", authority.to_ascii_lowercase()))
}

/// Parses a newline/comma/semicolon-separated list of rendezvous servers, normalizes and
/// deduplicates preserving order, falling back to `default_rendezvous_servers()` if empty.
pub fn parse_rendezvous_servers(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split(['\n', '\r', ',', ';']) {
        if let Some(normalized) = normalize_rendezvous_server(part) {
            if !out.contains(&normalized) {
                out.push(normalized);
            }
        }
    }
    if out.is_empty() {
        default_rendezvous_servers()
    } else {
        out
    }
}

/// Normalizes and deduplicates a slice of rendezvous server URLs, falling back to
/// `default_rendezvous_servers()` if no valid servers remain.
pub fn sanitize_rendezvous_servers(servers: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for entry in servers {
        if let Some(normalized) = normalize_rendezvous_server(entry) {
            if !out.contains(&normalized) {
                out.push(normalized);
            }
        }
    }
    if out.is_empty() {
        default_rendezvous_servers()
    } else {
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorizedDevice {
    pub fingerprint: String,
    pub name: String,
    pub trusted: bool,
    pub last_connected: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequest {
    pub id: Uuid,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceOutcome {
    Changed,
    Declined,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedAuthorityState {
    host_id: Uuid,
    host_fingerprint: String,
    password_salt: Option<String>,
    password_hash: Option<String>,
    #[serde(default)]
    temp_password: Option<String>,
    #[serde(default)]
    temp_password_rotation_mode: TempPasswordRotationMode,
    #[serde(default = "default_custom_rotation_minutes")]
    temp_password_rotation_minutes: u32,
    #[serde(default)]
    temp_password_updated_at_epoch_secs: u64,
    #[serde(default)]
    invite_enabled: bool,
    #[serde(default)]
    invite_link: Option<String>,
    #[serde(default)]
    owner_token: Option<String>,
    #[serde(default)]
    invitation_presentations: u64,
    #[serde(default)]
    devices: Vec<AuthorizedDevice>,
    #[serde(default)]
    rendezvous_servers: Vec<String>,
}

pub struct DeviceAccessAuthority {
    path: PathBuf,
    state: PersistedAuthorityState,
    session_password: Option<Zeroizing<String>>,
    temp_password: Zeroizing<String>,
    failed_attempts: Mutex<HashMap<String, VecDeque<Instant>>>,
    pending_approval: Option<ApprovalRequest>,
    pending_approval_fingerprint: Option<String>,
    last_approval_decision: Option<(Uuid, bool)>,
    revocation_epoch: Arc<AtomicU64>,
    password_epoch: Arc<AtomicU64>,
    temp_password_epoch: Arc<AtomicU64>,
    peer_revocation_epochs: Mutex<HashMap<String, u64>>,
}

impl DeviceAccessAuthority {
    pub fn open_default() -> Result<Self> {
        Self::open(
            local_data_dir()
                .join("PiuLink")
                .join("RustHost")
                .join("device-access.json"),
        )
    }

    pub fn open(path: PathBuf) -> Result<Self> {
        let bak_path = backup_path(&path);
        let state = if path.is_file() {
            let bytes = fs::read(&path)?;
            match serde_json::from_slice::<PersistedAuthorityState>(&bytes) {
                Ok(state) => state,
                Err(err) => {
                    if let Some((bak_state, bak_bytes)) = try_load_backup(&bak_path) {
                        eprintln!(
                            "[piulink-host-core] Corrupt device-access.json at {} ({err}); restored from backup {}",
                            path.display(),
                            bak_path.display()
                        );
                        atomic_write(&path, &bak_bytes)?;
                        bak_state
                    } else if is_truncated_empty_or_nul(&bytes) {
                        let q_path = quarantine_path(&path);
                        let _ = fs::rename(&path, &q_path);
                        eprintln!(
                            "[piulink-host-core] Empty/truncated device-access.json at {} ({err}); quarantined to {} and reinitialized fresh state",
                            path.display(),
                            q_path.display()
                        );
                        let fresh = Self::fresh_state();
                        if let Some(parent) = path.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        atomic_write(&path, &serde_json::to_vec_pretty(&fresh)?)?;
                        fresh
                    } else {
                        return Err(anyhow::anyhow!(
                            "Corrupt device-access.json at {} (refusing to reset authority state): {err}",
                            path.display()
                        ));
                    }
                }
            }
        } else if let Some((bak_state, bak_bytes)) = try_load_backup(&bak_path) {
            eprintln!(
                "[piulink-host-core] Missing device-access.json at {}; restored from backup {}",
                path.display(),
                bak_path.display()
            );
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            atomic_write(&path, &bak_bytes)?;
            bak_state
        } else {
            let fresh = Self::fresh_state();
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            atomic_write(&path, &serde_json::to_vec_pretty(&fresh)?)?;
            fresh
        };
        let mut state = state;
        let mut need_persist_temp = false;
        let temp_password = match state
            .temp_password
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(existing) => Zeroizing::new(existing.to_string()),
            None => {
                let generated = generate_temp_password();
                state.temp_password = Some((*generated).clone());
                state.temp_password_updated_at_epoch_secs = now_epoch_secs();
                need_persist_temp = true;
                generated
            }
        };
        if state.temp_password_rotation_minutes == 0 {
            state.temp_password_rotation_minutes = default_custom_rotation_minutes();
        }
        let mut authority = Self {
            path,
            state,
            session_password: None,
            temp_password,
            failed_attempts: Mutex::new(HashMap::new()),
            pending_approval: None,
            pending_approval_fingerprint: None,
            last_approval_decision: None,
            revocation_epoch: Arc::new(AtomicU64::new(0)),
            password_epoch: Arc::new(AtomicU64::new(0)),
            temp_password_epoch: Arc::new(AtomicU64::new(0)),
            peer_revocation_epochs: Mutex::new(HashMap::new()),
        };
        if need_persist_temp {
            let _ = authority.persist();
        }
        let _ = authority.sync_runtime_host_identity();
        Ok(authority)
    }

    /// Synchronizes `host_id` from sibling `state.json` (`root.uniqueid`) and
    /// `host_fingerprint` from sibling `host.pem` (SHA-256 of DER cert) so QR invites
    /// and Rendezvous registration always match the live `piulink-stream-host` identity.
    pub fn sync_runtime_host_identity(&mut self) -> bool {
        let Some(dir) = self.path.parent() else {
            return false;
        };
        let mut changed = false;

        if let Some(real_id) = read_stream_host_unique_id(&dir.join("state.json")) {
            if self.state.host_id != real_id {
                self.state.host_id = real_id;
                changed = true;
            }
        }
        if let Some(real_fp) = read_host_cert_sha256(&dir.join("host.pem")) {
            if self.state.host_fingerprint != real_fp {
                self.state.host_fingerprint = real_fp;
                changed = true;
            }
        }

        if let Some(owner) = self.state.owner_token.as_mut() {
            let lower = owner.trim().to_ascii_lowercase();
            if *owner != lower {
                *owner = lower;
                changed = true;
            }
        }
        if changed {
            if self.state.invite_enabled {
                if let Some(owner) = self.state.owner_token.as_deref() {
                    let hints = detect_lan_ipv4();
                    let primary = self.invite_service_base();
                    if let Ok(link) = build_invite_link(
                        &primary,
                        owner,
                        self.state.host_id,
                        &self.state.host_fingerprint,
                        &hints,
                    ) {
                        self.state.invite_link = Some(link);
                    }
                }
            }
            let _ = self.persist();
        }
        changed
    }

    fn fresh_state() -> PersistedAuthorityState {
        let mut seed = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut seed);
        let fp = sha256_upper_hex(&seed);
        PersistedAuthorityState {
            host_id: Uuid::new_v4(),
            host_fingerprint: fp,
            password_salt: None,
            password_hash: None,
            temp_password: Some((*generate_temp_password()).clone()),
            temp_password_rotation_mode: TempPasswordRotationMode::AfterUse,
            temp_password_rotation_minutes: default_custom_rotation_minutes(),
            temp_password_updated_at_epoch_secs: now_epoch_secs(),
            invite_enabled: false,
            invite_link: None,
            owner_token: None,
            invitation_presentations: 0,
            devices: Vec::new(),
            rendezvous_servers: default_rendezvous_servers(),
        }
    }

    fn persist(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        if self.path.is_file() {
            if let Ok(existing_bytes) = fs::read(&self.path) {
                if serde_json::from_slice::<PersistedAuthorityState>(&existing_bytes).is_ok() {
                    let _ = atomic_write(&backup_path(&self.path), &existing_bytes);
                }
            }
        }
        let bytes = serde_json::to_vec_pretty(&self.state)?;
        atomic_write(&self.path, &bytes)
    }

    pub fn host_id(&self) -> Uuid {
        self.state.host_id
    }

    pub fn remote_code(&self) -> String {
        derive_remote_code(self.state.host_id)
    }

    pub fn temp_password(&self) -> String {
        (*self.temp_password).clone()
    }

    pub fn temp_password_rotation_mode(&self) -> TempPasswordRotationMode {
        self.state.temp_password_rotation_mode
    }

    pub fn temp_password_rotation_minutes(&self) -> u32 {
        self.state.temp_password_rotation_minutes.clamp(1, 1440)
    }

    pub fn temp_password_updated_at_epoch_secs(&self) -> u64 {
        self.state.temp_password_updated_at_epoch_secs
    }

    pub fn should_rotate_temp_password_after_use(&self) -> bool {
        self.state.temp_password_rotation_mode == TempPasswordRotationMode::AfterUse
    }

    pub fn set_temp_password_rotation(
        &mut self,
        mode: TempPasswordRotationMode,
        custom_minutes: Option<u32>,
    ) -> Result<()> {
        if let Some(mins) = custom_minutes {
            if !(1..=1440).contains(&mins) {
                bail!("临时密码定时切换间隔需在 1 到 1440 分钟之间。");
            }
            self.state.temp_password_rotation_minutes = mins;
        } else if self.state.temp_password_rotation_minutes == 0 {
            self.state.temp_password_rotation_minutes = default_custom_rotation_minutes();
        }
        self.state.temp_password_rotation_mode = mode;
        if mode.interval_secs(self.state.temp_password_rotation_minutes).is_some() {
            self.state.temp_password_updated_at_epoch_secs = now_epoch_secs();
        }
        self.persist()?;
        Ok(())
    }

    /// Checks whether a timed temporary-password rotation interval has elapsed; if so,
    /// rotates immediately and persists the new password and timestamp.
    pub fn maybe_rotate_expired_temp_password(&mut self) -> bool {
        let Some(interval_secs) = self
            .state
            .temp_password_rotation_mode
            .interval_secs(self.state.temp_password_rotation_minutes)
        else {
            return false;
        };
        let now = now_epoch_secs();
        let last = self.state.temp_password_updated_at_epoch_secs;
        if last == 0 {
            self.state.temp_password_updated_at_epoch_secs = now;
            let _ = self.persist();
            return false;
        }
        if now >= last.saturating_add(interval_secs) {
            self.rotate_temp_password();
            return true;
        }
        false
    }

    pub fn rotate_temp_password(&mut self) -> String {
        let mut next = generate_temp_password();
        while next.as_str().eq_ignore_ascii_case(self.temp_password.as_str()) {
            next = generate_temp_password();
        }
        self.temp_password = next;
        self.state.temp_password = Some((*self.temp_password).clone());
        self.state.temp_password_updated_at_epoch_secs = now_epoch_secs();
        let _ = self.persist();
        self.prune_untrusted_devices_from_sidecars(false);
        self.temp_password_epoch.fetch_add(1, Ordering::Release);
        self.revocation_epoch.fetch_add(1, Ordering::Release);
        (*self.temp_password).clone()
    }

    pub fn set_temp_password(&mut self, custom: &str) -> Result<String> {
        let trimmed = custom.trim();
        if trimmed.len() < 4 || trimmed.len() > 32 {
            bail!("临时密码长度需在 4 到 32 个字符之间。");
        }
        if trimmed.chars().any(|c| c.is_control()) {
            bail!("临时密码不能包含控制字符。");
        }
        self.temp_password = Zeroizing::new(trimmed.to_string());
        self.state.temp_password = Some(trimmed.to_string());
        self.state.temp_password_updated_at_epoch_secs = now_epoch_secs();
        self.persist()?;
        self.prune_untrusted_devices_from_sidecars(false);
        self.temp_password_epoch.fetch_add(1, Ordering::Release);
        self.revocation_epoch.fetch_add(1, Ordering::Release);
        Ok(trimmed.to_string())
    }

    pub fn host_fingerprint(&self) -> &str {
        &self.state.host_fingerprint
    }

    pub fn set_host_fingerprint(&mut self, fp: &str) -> Result<()> {
        let normalized = fp.trim().to_ascii_uppercase();
        if !is_valid_fingerprint(&normalized) {
            bail!("Invalid host fingerprint.");
        }
        if self.state.host_fingerprint != normalized {
            self.state.host_fingerprint = normalized;
            self.persist()?;
        }
        Ok(())
    }

    pub fn has_password(&self) -> bool {
        self.state.password_hash.is_some()
    }

    pub fn has_any_password(&self) -> bool {
        self.has_password() || !self.temp_password.is_empty()
    }

    /// Reload persisted authority state from disk so `DisplayCompanionServer`,
    /// `LocalAccessServer`, and CLI processes always share the latest password and devices.
    pub fn reload_from_disk(&mut self) {
        if let Ok(raw) = fs::read_to_string(&self.path) {
            if let Ok(parsed) = serde_json::from_str::<PersistedAuthorityState>(&raw) {
                let pwd_changed = parsed.password_hash != self.state.password_hash
                    || parsed.password_salt != self.state.password_salt;
                let temp_changed = parsed.temp_password != self.state.temp_password
                    || parsed.temp_password_updated_at_epoch_secs
                        != self.state.temp_password_updated_at_epoch_secs;
                let mut revoked_fps = Vec::new();
                for old_dev in &self.state.devices {
                    let still_present_and_same = parsed.devices.iter().any(|d| {
                        d.fingerprint.eq_ignore_ascii_case(&old_dev.fingerprint)
                            && (!old_dev.trusted || d.trusted)
                    });
                    if !still_present_and_same {
                        revoked_fps.push(old_dev.fingerprint.to_ascii_uppercase());
                    }
                }
                if let Some(tp) = parsed
                    .temp_password
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    self.temp_password = Zeroizing::new(tp.to_string());
                }
                self.state = parsed;
                if pwd_changed {
                    self.password_epoch.fetch_add(1, Ordering::Release);
                    self.revocation_epoch.fetch_add(1, Ordering::Release);
                }
                if temp_changed {
                    self.temp_password_epoch.fetch_add(1, Ordering::Release);
                    self.revocation_epoch.fetch_add(1, Ordering::Release);
                }
                if !revoked_fps.is_empty() {
                    let rev = self.revocation_epoch.fetch_add(1, Ordering::AcqRel) + 1;
                    let mut map = self
                        .peer_revocation_epochs
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    for fp in revoked_fps {
                        map.insert(fp, rev);
                    }
                }
            }
        }
        let _ = self.sync_runtime_host_identity();
    }

    pub fn verify_password_for_peer_kind(
        &self,
        peer_key: &str,
        candidate: &str,
    ) -> std::result::Result<PasswordMatchKind, PasswordVerifyError> {
        let has_permanent =
            self.state.password_salt.is_some() && self.state.password_hash.is_some();
        let has_temp = !self.temp_password.is_empty();
        if !has_permanent && !has_temp {
            return Err(PasswordVerifyError::NotConfigured);
        }
        let key = {
            let trimmed = peer_key.trim();
            if trimmed.is_empty() {
                "local".to_string()
            } else {
                trimmed.to_string()
            }
        };
        let now = Instant::now();
        // Reserve one attempt slot under the rate-limit lock BEFORE running PBKDF2 so concurrent
        // brute-force requests share the exact burst quota without TOCTOU races.
        {
            let mut map = self
                .failed_attempts
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(attempts) = map.get_mut(&key) {
                prune_expired_attempts(attempts, now);
                if attempts.len() >= PASSWORD_RATE_LIMIT_MAX_FAILURES {
                    return Err(PasswordVerifyError::RateLimited);
                }
            }
            if !map.contains_key(&key) && map.len() >= PASSWORD_RATE_LIMIT_MAX_PEERS {
                map.retain(|_, attempts| {
                    prune_expired_attempts(attempts, now);
                    !attempts.is_empty()
                });
                if map.len() >= PASSWORD_RATE_LIMIT_MAX_PEERS {
                    if let Some(oldest_key) = map
                        .iter()
                        .min_by_key(|(_, attempts)| attempts.back().copied())
                        .map(|(k, _)| k.clone())
                    {
                        map.remove(&oldest_key);
                    }
                }
            }
            let attempts = map.entry(key.clone()).or_default();
            prune_expired_attempts(attempts, now);
            attempts.push_back(now);
        }

        let perm_matched: bool = match (&self.state.password_salt, &self.state.password_hash) {
            (Some(salt), Some(expected)) => {
                let candidate_buf = Zeroizing::new(candidate.to_string());
                let actual = hash_password(salt, &candidate_buf);
                actual.as_bytes().ct_eq(expected.as_bytes()).into()
            }
            _ => false,
        };

        let temp_matched: bool = if has_temp {
            let normalized = Zeroizing::new(candidate.trim().to_ascii_lowercase());
            let expected = Zeroizing::new(self.temp_password.trim().to_ascii_lowercase());
            normalized.as_bytes().ct_eq(expected.as_bytes()).into()
        } else {
            false
        };

        if perm_matched || temp_matched {
            let mut map = self
                .failed_attempts
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.remove(&key);
            Ok(if perm_matched {
                PasswordMatchKind::Permanent
            } else {
                PasswordMatchKind::Temporary
            })
        } else {
            Err(PasswordVerifyError::PasswordRejected)
        }
    }

    pub fn verify_password_for_peer(
        &self,
        peer_key: &str,
        candidate: &str,
    ) -> std::result::Result<(), PasswordVerifyError> {
        self.verify_password_for_peer_kind(peer_key, candidate)
            .map(|_| ())
    }

    pub fn verify_password_checked(&self, candidate: &str) -> std::result::Result<(), String> {
        self.verify_password_for_peer("local", candidate)
            .map_err(|e| e.to_string())
    }

    /// Verifies `candidate` strictly against the persisted permanent password (never accepts the
    /// in-memory temporary password), used when modifying or clearing the permanent password.
    fn verify_permanent_password_checked(&self, candidate: &str) -> std::result::Result<(), String> {
        let (Some(salt), Some(expected)) = (&self.state.password_salt, &self.state.password_hash)
        else {
            return Err(PasswordVerifyError::NotConfigured.to_string());
        };
        let key = "local".to_string();
        let now = Instant::now();
        {
            let mut map = self
                .failed_attempts
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(attempts) = map.get_mut(&key) {
                prune_expired_attempts(attempts, now);
                if attempts.len() >= PASSWORD_RATE_LIMIT_MAX_FAILURES {
                    return Err(PasswordVerifyError::RateLimited.to_string());
                }
            }
            let attempts = map.entry(key.clone()).or_default();
            prune_expired_attempts(attempts, now);
            attempts.push_back(now);
        }
        let candidate_buf = Zeroizing::new(candidate.to_string());
        let actual = hash_password(salt, &candidate_buf);
        let matched: bool = actual.as_bytes().ct_eq(expected.as_bytes()).into();
        if matched {
            let mut map = self
                .failed_attempts
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.remove(&key);
            Ok(())
        } else {
            Err(PasswordVerifyError::PasswordRejected.to_string())
        }
    }

    pub fn verify_password(&self, candidate: &str) -> bool {
        self.verify_password_checked(candidate).is_ok()
    }

    /// Returns the in-memory session password only if it was set during this process lifetime.
    /// Plaintext passwords are NEVER persisted to or loaded from disk.
    pub fn reveal_password(&self) -> Option<Zeroizing<String>> {
        self.session_password.clone()
    }

    pub fn set_password(
        &mut self,
        current_password: Option<&str>,
        new_password: &str,
    ) -> Result<()> {
        let new_pwd = Zeroizing::new(new_password.to_string());
        let len = new_pwd.chars().count();
        if !(8..=128).contains(&len)
            || new_pwd.chars().all(char::is_whitespace)
            || new_pwd.chars().any(char::is_control)
        {
            bail!("Password must be 8 to 128 characters without control characters.");
        }
        if self.has_password() {
            if let Some(current) = current_password.filter(|p| !p.is_empty()) {
                if let Err(msg) = self.verify_permanent_password_checked(current) {
                    bail!("{msg}");
                }
            } else {
                bail!("Current password is required.");
            }
        }
        let mut salt_bytes = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut salt_bytes);
        let salt = hex_upper(&salt_bytes);
        let hash = hash_password(&salt, &new_pwd);
        self.state.password_salt = Some(salt);
        self.state.password_hash = Some(hash);
        self.session_password = Some(new_pwd);
        for dev in &mut self.state.devices {
            dev.trusted = false;
        }
        self.persist()?;
        self.prune_untrusted_devices_from_sidecars(true);
        self.password_epoch.fetch_add(1, Ordering::Release);
        self.revocation_epoch.fetch_add(1, Ordering::Release);
        Ok(())
    }

    /// Local same-user owner password set/reset (does not require the old password).
    pub fn set_password_local(&mut self, new_password: &str) -> Result<()> {
        let new_pwd = Zeroizing::new(new_password.to_string());
        let len = new_pwd.chars().count();
        if !(8..=128).contains(&len)
            || new_pwd.chars().all(char::is_whitespace)
            || new_pwd.chars().any(char::is_control)
        {
            bail!("Password must be 8 to 128 characters without control characters.");
        }
        let mut salt_bytes = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut salt_bytes);
        let salt = hex_upper(&salt_bytes);
        let hash = hash_password(&salt, &new_pwd);
        self.state.password_salt = Some(salt);
        self.state.password_hash = Some(hash);
        self.session_password = Some(new_pwd);
        for dev in &mut self.state.devices {
            dev.trusted = false;
        }
        self.persist()?;
        self.prune_untrusted_devices_from_sidecars(true);
        self.password_epoch.fetch_add(1, Ordering::Release);
        self.revocation_epoch.fetch_add(1, Ordering::Release);
        Ok(())
    }

    pub fn clear_password(&mut self, current_password: Option<&str>) -> Result<()> {
        if self.has_password() {
            let Some(current) = current_password.filter(|p| !p.is_empty()) else {
                bail!("Current password is required.");
            };
            if let Err(msg) = self.verify_permanent_password_checked(current) {
                bail!("{msg}");
            }
        }
        self.state.password_salt = None;
        self.state.password_hash = None;
        self.session_password = None;
        for dev in &mut self.state.devices {
            dev.trusted = false;
        }
        self.persist()?;
        self.prune_untrusted_devices_from_sidecars(true);
        self.password_epoch.fetch_add(1, Ordering::Release);
        self.revocation_epoch.fetch_add(1, Ordering::Release);
        Ok(())
    }

    /// Monotonically incremented whenever any peer's trust is revoked, a peer is removed,
    /// or the host password is changed/cleared. Active sessions can poll this lock-free.
    pub fn revocation_epoch(&self) -> Arc<AtomicU64> {
        self.revocation_epoch.clone()
    }

    /// Monotonically incremented whenever the host password is changed or cleared.
    pub fn password_epoch(&self) -> Arc<AtomicU64> {
        self.password_epoch.clone()
    }

    /// Monotonically incremented whenever the temporary password is rotated or modified.
    pub fn temp_password_epoch(&self) -> Arc<AtomicU64> {
        self.temp_password_epoch.clone()
    }

    /// Returns `(password_epoch, temp_password_epoch, peer_revocation_epoch)` for binding
    /// and validating ephemeral 2-hour Companion mTLS grants.
    pub fn current_auth_epochs(&self, fingerprint: &str) -> (u64, u64, u64) {
        let pwd = self.password_epoch.load(Ordering::Acquire);
        let temp = self.temp_password_epoch.load(Ordering::Acquire);
        let key = fingerprint.trim().to_ascii_uppercase();
        let peer_rev = self
            .peer_revocation_epochs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .copied()
            .unwrap_or(0);
        (pwd, temp, peer_rev)
    }

    fn record_peer_revocation(&self, fingerprint: &str) {
        let rev = self.revocation_epoch.fetch_add(1, Ordering::AcqRel) + 1;
        let mut map = self
            .peer_revocation_epochs
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.insert(fingerprint.trim().to_ascii_uppercase(), rev);
    }

    /// Prunes untrusted device certificates from sibling `state.json` (and `file-transfer.json`
    /// when `clear_all` is true) so revoked / password-rotated devices cannot bypass `:48011`
    /// or resume `:48984/launch` using stale certificates.
    fn prune_untrusted_devices_from_sidecars(&self, clear_all_untrusted_in_state_json: bool) {
        let Some(dir) = self.path.parent() else {
            return;
        };
        let state_json = dir.join("state.json");
        let ft_json = dir.join("file-transfer.json");
        if clear_all_untrusted_in_state_json {
            let trusted_fps: Vec<String> = self
                .state
                .devices
                .iter()
                .filter(|d| d.trusted)
                .map(|d| d.fingerprint.to_ascii_uppercase())
                .collect();
            let _ = retain_only_trusted_in_state_json(&state_json, &trusted_fps);
        }
        for dev in &self.state.devices {
            if !dev.trusted {
                let _ = prune_paired_state_json(&state_json, &dev.fingerprint);
                let _ = prune_file_transfer_peer(&ft_json, &dev.fingerprint);
            }
        }
    }

    pub fn invite_enabled(&self) -> bool {
        self.state.invite_enabled
    }

    pub fn invite_link(&self) -> Option<&str> {
        if self.state.invite_enabled {
            self.state.invite_link.as_deref()
        } else {
            None
        }
    }

    pub fn invite_owner_token(&self) -> Option<&str> {
        if self.state.invite_enabled {
            self.state.owner_token.as_deref()
        } else {
            None
        }
    }

    pub fn rendezvous_servers(&self) -> Vec<String> {
        sanitize_rendezvous_servers(&self.state.rendezvous_servers)
    }

    pub fn invite_service_base(&self) -> String {
        self.rendezvous_servers()
            .into_iter()
            .next()
            .unwrap_or_else(|| INVITE_SERVICE_BASE.to_string())
    }

    pub fn set_rendezvous_servers(&mut self, servers: Vec<String>) -> Result<Vec<String>> {
        let sanitized = sanitize_rendezvous_servers(&servers);
        self.state.rendezvous_servers = sanitized.clone();
        if self.state.invite_enabled {
            if let Some(owner) = self.state.owner_token.as_deref() {
                let hints = detect_lan_ipv4();
                let primary = sanitized
                    .first()
                    .map(String::as_str)
                    .unwrap_or(INVITE_SERVICE_BASE);
                let link = build_invite_link(
                    primary,
                    owner,
                    self.state.host_id,
                    &self.state.host_fingerprint,
                    &hints,
                )?;
                self.state.invite_link = Some(link);
            }
        }
        self.persist()?;
        Ok(sanitized)
    }

    pub fn invitation_presentations(&self) -> u64 {
        self.state.invitation_presentations
    }

    pub fn enable_invite(&mut self) -> Result<String> {
        let expected_prefix = format!("{}join#", self.invite_service_base());
        let needs_rotate = !self.state.invite_enabled
            || self.state.invite_link.is_none()
            || self.state.owner_token.is_none()
            || !self
                .state
                .invite_link
                .as_deref()
                .is_some_and(|l| l.starts_with(&expected_prefix));
        if needs_rotate {
            self.rotate_invite()?;
        }
        Ok(self.state.invite_link.clone().unwrap_or_default())
    }

    pub fn rotate_invite(&mut self) -> Result<String> {
        let prev_revoke = if self.state.invite_enabled {
            self.state
                .owner_token
                .clone()
                .map(|old_owner| (old_owner, self.state.host_id, self.rendezvous_servers()))
        } else {
            None
        };
        let _ = self.sync_runtime_host_identity();
        let mut owner_bytes = Zeroizing::new([0u8; 32]);
        rand::thread_rng().fill_bytes(&mut *owner_bytes);
        let owner_hex = hex_lower(&*owner_bytes);
        let hints = detect_lan_ipv4();
        let primary = self.invite_service_base();
        let link = build_invite_link(
            &primary,
            &owner_hex,
            self.state.host_id,
            &self.state.host_fingerprint,
            &hints,
        )?;
        self.state.invite_enabled = true;
        self.state.owner_token = Some(owner_hex);
        self.state.invite_link = Some(link.clone());
        self.state.invitation_presentations = self.state.invitation_presentations.saturating_add(1);
        self.persist()?;
        #[cfg(not(test))]
        if let Some((old_owner, old_host_id, servers)) = prev_revoke {
            crate::direct_invite::spawn_revoke_presence_on_servers(
                servers,
                old_owner,
                old_host_id,
            );
        }
        #[cfg(test)]
        let _ = prev_revoke;
        Ok(link)
    }

    pub fn disable_invite(&mut self) -> Result<()> {
        let prev_revoke = if self.state.invite_enabled {
            self.state
                .owner_token
                .clone()
                .map(|old_owner| (old_owner, self.state.host_id, self.rendezvous_servers()))
        } else {
            None
        };
        self.state.invite_enabled = false;
        self.state.invite_link = None;
        self.state.owner_token = None;
        self.persist()?;
        #[cfg(not(test))]
        if let Some((old_owner, old_host_id, servers)) = prev_revoke {
            crate::direct_invite::spawn_revoke_presence_on_servers(
                servers,
                old_owner,
                old_host_id,
            );
        }
        #[cfg(test)]
        let _ = prev_revoke;
        Ok(())
    }

    pub fn pending_approval(&self) -> Option<ApprovalRequest> {
        self.pending_approval.clone()
    }

    pub fn set_pending_approval(&mut self, label: impl Into<String>) -> ApprovalRequest {
        let req = ApprovalRequest {
            id: Uuid::new_v4(),
            label: label.into(),
        };
        self.pending_approval = Some(req.clone());
        self.pending_approval_fingerprint = None;
        req
    }

    pub fn set_pending_approval_for_peer(
        &mut self,
        label: impl Into<String>,
        fingerprint: impl Into<String>,
    ) -> ApprovalRequest {
        let req = self.set_pending_approval(label);
        self.pending_approval_fingerprint = Some(fingerprint.into().trim().to_ascii_uppercase());
        req
    }

    /// Clears any active pending approval belonging to `fingerprint` (e.g., when the peer
    /// successfully authenticates with the host password concurrently) so the host approval
    /// prompt dismisses immediately.
    pub fn clear_pending_approval_for_peer(&mut self, fingerprint: &str) -> Option<Uuid> {
        let pending = self.pending_approval.as_ref()?;
        let fp_upper = fingerprint.trim().to_ascii_uppercase();
        let short_fp = &fp_upper[..12.min(fp_upper.len())];
        let matches = self
            .pending_approval_fingerprint
            .as_deref()
            .is_some_and(|pfp| pfp.eq_ignore_ascii_case(&fp_upper))
            || (!short_fp.is_empty() && pending.label.to_ascii_uppercase().contains(short_fp));
        if matches {
            let id = pending.id;
            self.pending_approval = None;
            self.pending_approval_fingerprint = None;
            self.last_approval_decision = Some((id, false));
            Some(id)
        } else {
            None
        }
    }

    pub fn cancel_pending_approval(&mut self, id: Uuid) -> bool {
        if self
            .pending_approval
            .as_ref()
            .is_some_and(|pending| pending.id == id)
        {
            self.pending_approval = None;
            self.pending_approval_fingerprint = None;
            true
        } else {
            false
        }
    }

    pub fn approve(&mut self, id: Uuid) -> bool {
        if self
            .pending_approval
            .as_ref()
            .is_some_and(|pending| pending.id == id)
        {
            self.pending_approval = None;
            self.pending_approval_fingerprint = None;
            self.last_approval_decision = Some((id, true));
            true
        } else {
            false
        }
    }

    pub fn reject_approval(&mut self, id: Uuid) -> bool {
        if self
            .pending_approval
            .as_ref()
            .is_some_and(|pending| pending.id == id)
        {
            self.pending_approval = None;
            self.pending_approval_fingerprint = None;
            self.last_approval_decision = Some((id, false));
            true
        } else {
            false
        }
    }

    pub fn take_approval_decision(&mut self, id: Uuid) -> Option<bool> {
        if self
            .last_approval_decision
            .is_some_and(|(decision_id, _)| decision_id == id)
        {
            self.last_approval_decision.take().map(|(_, approved)| approved)
        } else {
            None
        }
    }

    pub fn devices(&self) -> &[AuthorizedDevice] {
        &self.state.devices
    }

    pub fn register_device(&mut self, fingerprint: &str, name: &str, trusted: bool) -> Result<()> {
        if !is_valid_fingerprint(fingerprint) {
            bail!("Invalid device fingerprint.");
        }
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.encode_utf16().count() > 80 {
            bail!("Invalid device name.");
        }
        let now = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| "2026-01-01T00:00:00Z".to_string());
        let superseded_fps: Vec<String> = if !is_generic_device_name(trimmed) {
            self.state
                .devices
                .iter()
                .filter(|d| {
                    !d.fingerprint.eq_ignore_ascii_case(fingerprint)
                        && d.name.trim().eq_ignore_ascii_case(trimmed)
                })
                .map(|d| d.fingerprint.clone())
                .collect()
        } else {
            Vec::new()
        };
        if !superseded_fps.is_empty() {
            self.state.devices.retain(|d| {
                d.fingerprint.eq_ignore_ascii_case(fingerprint)
                    || !d.name.trim().eq_ignore_ascii_case(trimmed)
            });
            if let Some(dir) = self.path.parent() {
                let state_json = dir.join("state.json");
                for old_fp in &superseded_fps {
                    let _ = prune_paired_state_json(&state_json, old_fp);
                }
            }
        }
        if let Some(existing) = self
            .state
            .devices
            .iter_mut()
            .find(|d| d.fingerprint == fingerprint)
        {
            existing.name = trimmed.to_string();
            existing.trusted = trusted;
            existing.last_connected = now;
        } else {
            if self.state.devices.len() >= MAX_AUTHORIZED_DEVICES {
                bail!("Authorized device limit ({MAX_AUTHORIZED_DEVICES}) reached.");
            }
            self.state.devices.push(AuthorizedDevice {
                fingerprint: fingerprint.to_string(),
                name: trimmed.to_string(),
                trusted,
                last_connected: now,
            });
        }
        self.persist()
    }

    pub fn trust_device(&mut self, fingerprint: &str, trusted: bool) -> Result<DeviceOutcome> {
        let Some(dev) = self
            .state
            .devices
            .iter_mut()
            .find(|d| d.fingerprint.eq_ignore_ascii_case(fingerprint))
        else {
            return Ok(DeviceOutcome::Declined);
        };
        dev.trusted = trusted;
        self.persist()?;
        if !trusted {
            if let Some(dir) = self.path.parent() {
                let _ = prune_paired_state_json(&dir.join("state.json"), fingerprint);
                let _ = prune_file_transfer_peer(&dir.join("file-transfer.json"), fingerprint)?;
            }
            self.record_peer_revocation(fingerprint);
        }
        Ok(DeviceOutcome::Changed)
    }

    pub fn remove_device(&mut self, fingerprint: &str) -> Result<DeviceOutcome> {
        let before = self.state.devices.len();
        self.state
            .devices
            .retain(|d| !d.fingerprint.eq_ignore_ascii_case(fingerprint));
        let removed_from_authority = self.state.devices.len() != before;
        if removed_from_authority {
            self.persist()?;
        }
        let removed_from_state_json = self
            .path
            .parent()
            .map(|dir| prune_paired_state_json(&dir.join("state.json"), fingerprint))
            .transpose()?
            .unwrap_or(false);
        let removed_from_file_transfer = self
            .path
            .parent()
            .map(|dir| prune_file_transfer_peer(&dir.join("file-transfer.json"), fingerprint))
            .transpose()?
            .unwrap_or(false);
        if removed_from_authority || removed_from_state_json || removed_from_file_transfer {
            self.record_peer_revocation(fingerprint);
            Ok(DeviceOutcome::Changed)
        } else {
            Ok(DeviceOutcome::Declined)
        }
    }
}

fn prune_expired_attempts(attempts: &mut VecDeque<Instant>, now: Instant) {
    while let Some(&front) = attempts.front() {
        if now.saturating_duration_since(front) >= PASSWORD_RATE_LIMIT_WINDOW {
            attempts.pop_front();
        } else {
            break;
        }
    }
}

fn is_generic_device_name(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("remote device")
        || trimmed.eq_ignore_ascii_case("piulink")
        || trimmed.eq_ignore_ascii_case("unknown")
        || trimmed == "未知设备"
}

/// Retains only certificates whose DER SHA-256 or SPKI SHA-256 is in `trusted_upper_fps`.
fn retain_only_trusted_in_state_json(
    state_json_path: &std::path::Path,
    trusted_upper_fps: &[String],
) -> Result<bool> {
    if !state_json_path.is_file() {
        return Ok(false);
    }
    let raw = fs::read_to_string(state_json_path)?;
    let Ok(mut json) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(false);
    };
    let Some(devices) = json
        .get_mut("root")
        .and_then(|r| r.get_mut("named_devices"))
        .and_then(|d| d.as_array_mut())
    else {
        return Ok(false);
    };
    let before = devices.len();
    devices.retain(|dev| {
        let Some(pem) = dev.get("cert").and_then(|c| c.as_str()) else {
            return false;
        };
        let mut cursor = std::io::Cursor::new(pem.as_bytes());
        let Some(Ok(cert)) = rustls_pemfile::certs(&mut cursor).next() else {
            return false;
        };
        let cert_fp = crate::tls_identity::compute_cert_sha256_upper(&cert);
        if trusted_upper_fps.iter().any(|t| t.eq_ignore_ascii_case(&cert_fp)) {
            return true;
        }
        if let Ok(spki_fp) = crate::tls_identity::compute_spki_sha256_upper(&cert) {
            if trusted_upper_fps.iter().any(|t| t.eq_ignore_ascii_case(&spki_fp)) {
                return true;
            }
        }
        false
    });
    if devices.len() == before {
        return Ok(false);
    }
    let bytes = serde_json::to_vec_pretty(&json)?;
    atomic_write(state_json_path, &bytes)?;
    Ok(true)
}

/// Removes any client certificate matching `fingerprint` (by SHA-256 of DER cert
/// or SHA-256 of SPKI) from sibling `state.json` (`root.named_devices`).
fn prune_paired_state_json(state_json_path: &std::path::Path, fingerprint: &str) -> Result<bool> {
    if !state_json_path.is_file() {
        return Ok(false);
    }
    let raw = fs::read_to_string(state_json_path)?;
    let Ok(mut json) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(false);
    };
    let Some(devices) = json
        .get_mut("root")
        .and_then(|r| r.get_mut("named_devices"))
        .and_then(|d| d.as_array_mut())
    else {
        return Ok(false);
    };
    let before = devices.len();
    devices.retain(|dev| {
        let Some(pem) = dev.get("cert").and_then(|c| c.as_str()) else {
            return true;
        };
        let mut cursor = std::io::Cursor::new(pem.as_bytes());
        let Some(Ok(cert)) = rustls_pemfile::certs(&mut cursor).next() else {
            return true;
        };
        let cert_fp = crate::tls_identity::compute_cert_sha256_upper(&cert);
        if cert_fp.eq_ignore_ascii_case(fingerprint) {
            return false;
        }
        if let Ok(spki_fp) = crate::tls_identity::compute_spki_sha256_upper(&cert) {
            if spki_fp.eq_ignore_ascii_case(fingerprint) {
                return false;
            }
        }
        true
    });
    if devices.len() == before {
        return Ok(false);
    }
    let bytes = serde_json::to_vec_pretty(&json)?;
    atomic_write(state_json_path, &bytes)?;
    Ok(true)
}

/// Removes any paired peer matching `fingerprint` from sibling `file-transfer.json`
/// so revoked devices cannot continue uploading to TCP 48012 or receiving outbound
/// shared files/text.
fn prune_file_transfer_peer(
    transfer_json_path: &std::path::Path,
    fingerprint: &str,
) -> Result<bool> {
    if !transfer_json_path.is_file() {
        return Ok(false);
    }
    let raw = fs::read_to_string(transfer_json_path)?;
    let Ok(mut json) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(false);
    };
    let Some(peers) = json.get_mut("peers").and_then(|p| p.as_array_mut()) else {
        return Ok(false);
    };
    let before = peers.len();
    peers.retain(|peer| {
        let Some(fp) = peer
            .get("certificateFingerprint")
            .or_else(|| peer.get("certificate_fingerprint"))
            .and_then(|v| v.as_str())
        else {
            return true;
        };
        !fp.eq_ignore_ascii_case(fingerprint)
    });
    if peers.len() == before {
        return Ok(false);
    }
    let bytes = serde_json::to_vec_pretty(&json)?;
    atomic_write(transfer_json_path, &bytes)?;
    Ok(true)
}

fn read_stream_host_unique_id(state_json_path: &std::path::Path) -> Option<Uuid> {
    let raw = fs::read_to_string(state_json_path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let id_str = val
        .get("root")
        .and_then(|r| r.get("uniqueid"))
        .and_then(|v| v.as_str())
        .or_else(|| val.get("uniqueid").and_then(|v| v.as_str()))?;
    Uuid::parse_str(id_str.trim()).ok()
}

/// Computes `SHA-256(SubjectPublicKeyInfo DER)` of `host.pem` (uppercase hex),
/// matching `DirectInviteTunnel.java:384` (`MessageDigest("SHA-256").digest(cert.getPublicKey().getEncoded())`).
fn read_host_cert_sha256(cert_pem_path: &std::path::Path) -> Option<String> {
    let raw = fs::read_to_string(cert_pem_path).ok()?;
    let mut reader = std::io::Cursor::new(raw.as_bytes());
    let cert_der = rustls_pemfile::certs(&mut reader).next()?.ok()?;
    let (_, parsed) = x509_parser::parse_x509_certificate(cert_der.as_ref()).ok()?;
    Some(sha256_upper_hex(parsed.tbs_certificate.subject_pki.raw))
}

pub fn is_valid_fingerprint(fp: &str) -> bool {
    fp.len() == 64
        && fp
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
}

/// Computes `room = sha256_lower_hex("{owner}\n{host_id:D}")`, matching `HostInvite.FromOwner`.
pub fn compute_invite_room(owner: &str, host_id: Uuid) -> String {
    let payload = format!("{owner}\n{host_id}");
    hex_lower(&Sha256::digest(payload.as_bytes()))
}

/// Computes `access_secret = hmac_sha256_upper_hex(hex_decode(owner), "piulink-device-invite-v1\n{host_id:D}")`,
/// matching `HostInvite.WithDeviceAccess`.
pub fn compute_invite_access_secret(owner: &str, host_id: Uuid) -> Result<String> {
    let key = Zeroizing::new(hex_decode(owner)?);
    let mut mac = Hmac::<Sha256>::new_from_slice(&key)
        .map_err(|e| anyhow::anyhow!("Invalid HMAC key: {e}"))?;
    let msg = format!("piulink-device-invite-v1\n{host_id}");
    mac.update(msg.as_bytes());
    let tag = mac.finalize().into_bytes();
    Ok(hex_upper(&tag))
}

/// Formats a canonical `HostInvite` join link matching `packages/rendezvous/HostInvite.cs`:
/// `{service_base}join#{room}.{host_id:D}.{host_key}.{access_secret}.{local_hints}`
pub fn build_invite_link(
    service_base: &str,
    owner: &str,
    host_id: Uuid,
    host_fingerprint: &str,
    local_hints: &[String],
) -> Result<String> {
    let room = compute_invite_room(owner, host_id);
    let access_secret = compute_invite_access_secret(owner, host_id)?;
    let mut hints = Vec::new();
    for h in local_hints {
        if let Ok(ip) = h.parse::<std::net::Ipv4Addr>() {
            if crate::diagnostics::is_local_hint_ipv4(ip) {
                let s = ip.to_string();
                if !hints.contains(&s) {
                    hints.push(s);
                    if hints.len() == 4 {
                        break;
                    }
                }
            }
        }
    }
    let hints_str = hints.join("~");
    Ok(format!(
        "{service_base}join#{room}.{host_id}.{host_fingerprint}.{access_secret}.{hints_str}"
    ))
}

pub fn hex_decode(hex: &str) -> Result<Vec<u8>> {
    if hex.len() % 2 != 0 {
        bail!("Invalid hex string length.");
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let hi = from_hex_nibble(pair[0])?;
        let lo = from_hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn from_hex_nibble(b: u8) -> Result<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => bail!("Invalid hex character."),
    }
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;
    let mut key_block = Zeroizing::new([0u8; BLOCK_SIZE]);
    if key.len() > BLOCK_SIZE {
        let digest = Sha256::digest(key);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = Zeroizing::new([0x36u8; BLOCK_SIZE]);
    let mut opad = Zeroizing::new([0x5cu8; BLOCK_SIZE]);
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(&*ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(&*opad);
    outer.update(inner_hash);
    let out = outer.finalize();
    let mut res = [0u8; 32];
    res.copy_from_slice(&out);
    res
}

fn pbkdf2_hmac_sha256_32(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut salt_block = Vec::with_capacity(salt.len() + 4);
    salt_block.extend_from_slice(salt);
    salt_block.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac_sha256(password, &salt_block);
    let mut dk = u;
    for _ in 1..iterations {
        u = hmac_sha256(password, &u);
        for (d, x) in dk.iter_mut().zip(u.iter()) {
            *d ^= *x;
        }
    }
    dk
}

fn hash_password(salt: &str, password: &str) -> String {
    let dk = Zeroizing::new(pbkdf2_hmac_sha256_32(
        password.as_bytes(),
        salt.as_bytes(),
        PBKDF2_ITERATIONS,
    ));
    format!("pbkdf2-sha256${PBKDF2_ITERATIONS}${}", hex_upper(&*dk))
}

fn sha256_upper_hex(data: &[u8]) -> String {
    hex_upper(&Sha256::digest(data))
}

fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

fn backup_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

fn quarantine_path(path: &Path) -> PathBuf {
    let now = OffsetDateTime::now_utc();
    let ts = format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
    );
    let mut os = path.as_os_str().to_os_string();
    os.push(format!(".corrupt.{ts}"));
    let candidate = PathBuf::from(&os);
    if !candidate.exists() {
        return candidate;
    }
    os.push(format!(".{}", &Uuid::new_v4().simple().to_string()[..8]));
    PathBuf::from(os)
}

fn try_load_backup(bak_path: &Path) -> Option<(PersistedAuthorityState, Vec<u8>)> {
    if !bak_path.is_file() {
        return None;
    }
    let bytes = fs::read(bak_path).ok()?;
    let state = serde_json::from_slice::<PersistedAuthorityState>(&bytes).ok()?;
    Some((state, bytes))
}

fn is_truncated_empty_or_nul(bytes: &[u8]) -> bool {
    let stripped = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    stripped
        .iter()
        .all(|&b| b == 0 || b.is_ascii_whitespace())
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "piulink-auth-{tag}-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir.join("device-access.json")
    }

    #[test]
    fn pbkdf2_hmac_sha256_matches_rfc_vectors() {
        let dk1 = pbkdf2_hmac_sha256_32(b"password", b"salt", 1);
        assert_eq!(
            hex_lower(&dk1),
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );
        let dk2 = pbkdf2_hmac_sha256_32(b"password", b"salt", 2);
        assert_eq!(
            hex_lower(&dk2),
            "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43"
        );
    }

    #[test]
    fn password_is_never_persisted_in_plaintext_and_cannot_be_bypassed() {
        let path = temp_path("no-plain");
        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();
        auth.set_password(None, "SecretPass99").unwrap();

        let disk_json = fs::read_to_string(&path).unwrap();
        assert!(!disk_json.contains("SecretPass99"));
        assert!(!disk_json.contains("passwordPlainCached"));
        assert!(disk_json.contains("pbkdf2-sha256$100000$"));

        // Bypassing set_password or clear_password with None must fail
        assert!(auth.set_password(None, "NewSecret99").is_err());
        assert!(auth.clear_password(None).is_err());

        // Reloading from disk does NOT restore plaintext
        let reloaded = DeviceAccessAuthority::open(path.clone()).unwrap();
        assert!(reloaded.has_password());
        assert!(reloaded.reveal_password().is_none());
        assert!(reloaded.verify_password("SecretPass99"));

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn corrupt_device_access_json_fails_closed() {
        let path = temp_path("corrupt");
        fs::write(&path, b"{not valid json!!!").unwrap();
        assert!(DeviceAccessAuthority::open(path.clone()).is_err());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn persist_writes_backup_and_recovers_from_bak_on_corrupt_primary() {
        let path = temp_path("bak-recover");
        let bak = backup_path(&path);
        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();
        let original_host_id = auth.host_id();
        auth.set_password(None, "BackupPass99").unwrap();
        // Second persist writes the state with password into `.bak`.
        let _ = auth.enable_invite().unwrap();
        assert!(bak.is_file(), "persist must keep a .bak backup of the previous valid file");

        // Simulate power-loss truncation (0-byte) on primary file -> recovers from .bak
        fs::write(&path, b"").unwrap();
        let recovered = DeviceAccessAuthority::open(path.clone()).unwrap();
        assert_eq!(recovered.host_id(), original_host_id);
        assert!(recovered.has_password());
        assert!(recovered.verify_password("BackupPass99"));
        // Primary file should be restored and valid JSON on disk
        let restored_bytes = fs::read(&path).unwrap();
        assert!(serde_json::from_slice::<PersistedAuthorityState>(&restored_bytes).is_ok());

        // Simulate non-empty corrupt JSON on primary file when valid .bak exists -> recovers from .bak
        fs::write(&path, b"{broken json").unwrap();
        let recovered2 = DeviceAccessAuthority::open(path.clone()).unwrap();
        assert_eq!(recovered2.host_id(), original_host_id);
        assert!(recovered2.verify_password("BackupPass99"));

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn empty_whitespace_and_nul_files_quarantine_and_recover_fresh_state() {
        let cases: &[(&str, &[u8])] = &[
            ("zero-byte", b""),
            ("whitespace-only", b"   \r\n\t  "),
            ("all-nul", &[0u8; 64]),
            ("bom-and-nul", &[0xEF, 0xBB, 0xBF, 0, 0, b' ', b'\n']),
        ];
        for (tag, payload) in cases {
            let path = temp_path(tag);
            fs::write(&path, payload).unwrap();

            let auth = DeviceAccessAuthority::open(path.clone())
                .unwrap_or_else(|e| panic!("case {tag} should recover fresh state, got: {e}"));
            assert!(!auth.has_password());

            // Primary file must now be valid JSON on disk
            let fresh_bytes = fs::read(&path).unwrap();
            assert!(serde_json::from_slice::<PersistedAuthorityState>(&fresh_bytes).is_ok());

            // Original truncated file must be quarantined as device-access.json.corrupt.<timestamp>
            let parent = path.parent().unwrap();
            let quarantined: Vec<_> = fs::read_dir(parent)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .starts_with("device-access.json.corrupt.")
                })
                .collect();
            assert_eq!(
                quarantined.len(),
                1,
                "case {tag} must quarantine truncated file to device-access.json.corrupt.<timestamp>"
            );
            assert_eq!(fs::read(quarantined[0].path()).unwrap(), *payload);

            let _ = fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn missing_primary_recovers_from_valid_backup() {
        let path = temp_path("missing-primary");
        let bak = backup_path(&path);
        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();
        let original_host_id = auth.host_id();
        auth.set_password(None, "MissingPass99").unwrap();
        let _ = auth.enable_invite().unwrap();
        assert!(bak.is_file());

        fs::remove_file(&path).unwrap();
        let recovered = DeviceAccessAuthority::open(path.clone()).unwrap();
        assert_eq!(recovered.host_id(), original_host_id);
        assert!(recovered.verify_password("MissingPass99"));
        assert!(path.is_file());

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn password_rate_limiter_blocks_after_twelve_failures() {
        let path = temp_path("ratelimit");
        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();
        auth.set_password(None, "CorrectPass99").unwrap();
        for _ in 0..PASSWORD_RATE_LIMIT_MAX_FAILURES {
            assert_eq!(
                auth.verify_password_for_peer("peer-a", "WrongPass99"),
                Err(PasswordVerifyError::PasswordRejected)
            );
        }
        assert_eq!(
            auth.verify_password_for_peer("peer-a", "CorrectPass99"),
            Err(PasswordVerifyError::RateLimited)
        );
        // Other peers and local verification must not be locked out by peer-a.
        assert_eq!(
            auth.verify_password_for_peer("peer-b", "CorrectPass99"),
            Ok(())
        );
        assert!(auth.verify_password_checked("CorrectPass99").is_ok());

        // Local rate limit still blocks local attempts after 12 failures.
        for _ in 0..PASSWORD_RATE_LIMIT_MAX_FAILURES {
            assert!(!auth.verify_password("WrongPass99"));
        }
        let err = auth.verify_password_checked("CorrectPass99").unwrap_err();
        assert!(err.contains("Too many failed password attempts"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn password_rate_limiter_caps_tracked_peer_map() {
        let path = temp_path("ratelimit-cap");
        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();
        auth.set_password(None, "CorrectPass99").unwrap();
        {
            let mut map = auth.failed_attempts.lock().unwrap();
            let now = Instant::now();
            for i in 0..PASSWORD_RATE_LIMIT_MAX_PEERS {
                let mut dq = VecDeque::new();
                dq.push_back(now);
                map.insert(format!("peer-{i}"), dq);
            }
        }
        assert_eq!(
            auth.verify_password_for_peer("peer-overflow", "WrongPass99"),
            Err(PasswordVerifyError::PasswordRejected)
        );
        let map = auth.failed_attempts.lock().unwrap();
        assert!(map.len() <= PASSWORD_RATE_LIMIT_MAX_PEERS);
        assert!(map.contains_key("peer-overflow"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn invite_link_matches_canonical_join_format() {
        let path = temp_path("invite");
        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();
        let link = auth.enable_invite().unwrap();
        let owner = auth
            .invite_owner_token()
            .expect("owner token must be persisted when invite is enabled")
            .to_string();
        assert_eq!(owner.len(), 64);
        assert!(owner
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert_eq!(auth.invite_service_base(), "https://47.93.41.226:8443/piulink/");

        let fragment = link
            .strip_prefix("https://47.93.41.226:8443/piulink/join#")
            .expect("invite link must use official HostInvite.Base URL");
        let parts: Vec<&str> = fragment.splitn(5, '.').collect();
        assert_eq!(parts.len(), 5);
        assert_eq!(parts[0], compute_invite_room(&owner, auth.host_id()));
        assert_eq!(parts[1], auth.host_id().to_string());
        assert_eq!(parts[2], auth.host_fingerprint());
        assert_eq!(
            parts[3],
            compute_invite_access_secret(&owner, auth.host_id()).unwrap()
        );
        if !parts[4].is_empty() {
            for hint in parts[4].split('~') {
                let ip: std::net::Ipv4Addr = hint.parse().expect("valid IPv4 hint");
                assert!(crate::diagnostics::is_local_hint_ipv4(ip));
                assert!(!(ip.octets()[0] == 198 && (ip.octets()[1] == 18 || ip.octets()[1] == 19)));
            }
        }
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn invite_room_and_hmac_access_secret_match_host_invite_cs_spec() {
        // Fixed vector matching HostInvite.FromOwner & HostInvite.WithDeviceAccess:
        // owner = 32 bytes of 0x42 ("42" * 32)
        // hostId = 11111111-2222-3333-4444-555555555555
        let owner = "42".repeat(32);
        let host_id = Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();
        let room = compute_invite_room(&owner, host_id);
        let expected_room = hex_lower(&Sha256::digest(
            format!("{owner}\n11111111-2222-3333-4444-555555555555").as_bytes(),
        ));
        assert_eq!(room, expected_room);

        let secret = compute_invite_access_secret(&owner, host_id).unwrap();
        let expected_secret = hex_upper(&hmac_sha256(
            &[0x42u8; 32],
            b"piulink-device-invite-v1\n11111111-2222-3333-4444-555555555555",
        ));
        assert_eq!(secret, expected_secret);

        let link = build_invite_link(
            INVITE_SERVICE_BASE,
            &owner,
            host_id,
            &"AB".repeat(32),
            &[
                "198.18.0.1".to_string(),
                "192.168.1.50".to_string(),
                "100.80.1.2".to_string(),
            ],
        )
        .unwrap();
        assert_eq!(
            link,
            format!(
                "{INVITE_SERVICE_BASE}join#{expected_room}.11111111-2222-3333-4444-555555555555.{}.{expected_secret}.192.168.1.50~100.80.1.2",
                "AB".repeat(32)
            )
        );
    }

    #[test]
    fn rendezvous_server_normalization_parsing_and_persistence() {
        assert_eq!(
            normalize_rendezvous_server("https://Example.COM:8443"),
            Some("https://example.com:8443/piulink/".to_string())
        );
        assert_eq!(
            normalize_rendezvous_server("  https://atipiu.org:8443/piulink  "),
            Some("https://atipiu.org:8443/piulink/".to_string())
        );
        assert_eq!(
            normalize_rendezvous_server("https://47.93.41.226:8443/piulink///"),
            Some("https://47.93.41.226:8443/piulink/".to_string())
        );
        assert_eq!(
            normalize_rendezvous_server("https://[2001:db8::1]:8443"),
            Some("https://[2001:db8::1]:8443/piulink/".to_string())
        );
        assert_eq!(normalize_rendezvous_server("http://insecure.example:8443"), None);
        assert_eq!(normalize_rendezvous_server("https://bad.example/other"), None);
        assert_eq!(normalize_rendezvous_server(""), None);

        let parsed = parse_rendezvous_servers(
            "https://custom.example:9443\nhttps://atipiu.org:8443/piulink/, https://CUSTOM.example:9443/piulink; invalid",
        );
        assert_eq!(
            parsed,
            vec![
                "https://custom.example:9443/piulink/".to_string(),
                "https://atipiu.org:8443/piulink/".to_string(),
            ]
        );
        assert_eq!(parse_rendezvous_servers("   \n , ; "), default_rendezvous_servers());

        let path = temp_path("rendezvous");
        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();
        assert_eq!(auth.rendezvous_servers(), default_rendezvous_servers());
        assert_eq!(auth.invite_service_base(), "https://47.93.41.226:8443/piulink/");

        let _ = auth.enable_invite().unwrap();
        let saved = auth
            .set_rendezvous_servers(vec![
                "https://relay-a.example:8443".to_string(),
                "https://atipiu.org:8443/piulink".to_string(),
            ])
            .unwrap();
        assert_eq!(
            saved,
            vec![
                "https://relay-a.example:8443/piulink/".to_string(),
                "https://atipiu.org:8443/piulink/".to_string(),
            ]
        );
        assert_eq!(auth.invite_service_base(), "https://relay-a.example:8443/piulink/");
        assert!(auth
            .invite_link()
            .unwrap()
            .starts_with("https://relay-a.example:8443/piulink/join#"));

        let reloaded = DeviceAccessAuthority::open(path.clone()).unwrap();
        assert_eq!(reloaded.rendezvous_servers(), saved);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn remove_device_cleans_both_authority_and_sibling_state_json() {
        let path = temp_path("remove-state-json");
        let dir = path.parent().unwrap();
        let client_a = crate::tls_identity::HostTlsIdentity::generate().unwrap();
        let client_b = crate::tls_identity::HostTlsIdentity::generate().unwrap();

        let state_json_path = dir.join("state.json");
        fs::write(
            &state_json_path,
            serde_json::to_vec_pretty(&serde_json::json!({
                "root": {
                    "uniqueid": "11111111-2222-3333-4444-555555555555",
                    "named_devices": [
                        { "uuid": "dev-a", "name": "Phone A", "cert": client_a.cert_pem },
                        { "uuid": "dev-b", "name": "Phone B", "cert": client_b.cert_pem }
                    ]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();
        auth.register_device(&client_a.fingerprint_sha256_upper, "Phone A", true)
            .unwrap();
        auth.register_device(&client_b.fingerprint_sha256_upper, "Phone B", false)
            .unwrap();

        let outcome = auth
            .remove_device(&client_a.fingerprint_sha256_upper)
            .unwrap();
        assert_eq!(outcome, DeviceOutcome::Changed);
        assert_eq!(auth.devices().len(), 1);
        assert_eq!(auth.devices()[0].fingerprint, client_b.fingerprint_sha256_upper);

        let state_after: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&state_json_path).unwrap()).unwrap();
        let named = state_after["root"]["named_devices"].as_array().unwrap();
        assert_eq!(named.len(), 1);
        assert_eq!(named[0]["uuid"], "dev-b");

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn password_change_revokes_trusted_devices() {
        let is_trusted = |auth: &DeviceAccessAuthority, fp: &str| {
            auth.devices().iter().any(|d| d.fingerprint == fp && d.trusted)
        };
        let path = temp_path("pwd-revoke-trust");
        let dir = path.parent().unwrap();
        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();
        auth.set_password(None, "InitialPass99").unwrap();

        let fp_a = "A".repeat(64);
        let fp_b = "B".repeat(64);
        auth.register_device(&fp_a, "Device A", true).unwrap();
        auth.register_device(&fp_b, "Device B", false).unwrap();
        assert!(is_trusted(&auth, &fp_a));
        assert!(!is_trusted(&auth, &fp_b));

        // Changing password via set_password revokes previously trusted devices.
        auth.set_password(Some("InitialPass99"), "RotatedPass99").unwrap();
        assert!(!is_trusted(&auth, &fp_a));
        assert!(!is_trusted(&auth, &fp_b));
        let reloaded = DeviceAccessAuthority::open(path.clone()).unwrap();
        assert!(!is_trusted(&reloaded, &fp_a));

        // Re-trusting and resetting via set_password_local also revokes trust.
        auth.trust_device(&fp_a, true).unwrap();
        assert!(is_trusted(&auth, &fp_a));
        auth.set_password_local("LocalResetPass99").unwrap();
        assert!(!is_trusted(&auth, &fp_a));
        let reloaded2 = DeviceAccessAuthority::open(path.clone()).unwrap();
        assert!(!is_trusted(&reloaded2, &fp_a));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn derive_remote_code_is_deterministic_and_formatted() {
        let id = Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();
        let code1 = derive_remote_code(id);
        let code2 = derive_remote_code(id);
        assert_eq!(code1, code2);
        assert_eq!(code1.len(), 9);
        assert!(code1.bytes().all(|b| b.is_ascii_digit()));
        let numeric: u64 = code1.parse().unwrap();
        assert!((100_000_000..=999_999_999).contains(&numeric));

        let formatted = format_remote_code(&code1);
        assert_eq!(formatted.len(), 11);
        assert_eq!(
            formatted,
            format!("{} {} {}", &code1[0..3], &code1[3..6], &code1[6..9])
        );
        assert_eq!(format_remote_code("123456789"), "123 456 789");

        let other_id = Uuid::parse_str("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee").unwrap();
        assert_ne!(derive_remote_code(other_id), code1);
    }

    #[test]
    fn temp_password_verification_is_case_insensitive_and_rotation_invalidates_old() {
        let path = temp_path("temp-pwd");
        let dir = path.parent().unwrap();
        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();

        assert!(!auth.has_password());
        assert!(auth.has_any_password());

        let old_temp = auth.temp_password();
        assert_eq!(old_temp.len(), TEMP_PASSWORD_LEN);
        assert!(old_temp
            .bytes()
            .all(|b| TEMP_PASSWORD_ALPHABET.contains(&b)));

        // Exact, uppercase, and whitespace-padded variants all match.
        assert_eq!(
            auth.verify_password_for_peer("peer-temp", &old_temp),
            Ok(())
        );
        assert_eq!(
            auth.verify_password_for_peer("peer-temp", &old_temp.to_ascii_uppercase()),
            Ok(())
        );
        assert_eq!(
            auth.verify_password_for_peer("peer-temp", &format!("  {}  ", old_temp.to_ascii_uppercase())),
            Ok(())
        );
        assert_eq!(
            auth.verify_password_for_peer("peer-temp", "wrong1"),
            Err(PasswordVerifyError::PasswordRejected)
        );

        // Rotate until different (probabilistically 1st try, loop guards 1-in-31^6 collision).
        let mut new_temp = auth.rotate_temp_password();
        while new_temp == old_temp {
            new_temp = auth.rotate_temp_password();
        }
        assert_eq!(auth.temp_password(), new_temp);
        assert_eq!(
            auth.verify_password_for_peer("peer-temp", &old_temp),
            Err(PasswordVerifyError::PasswordRejected)
        );
        assert_eq!(
            auth.verify_password_for_peer("peer-temp", &new_temp),
            Ok(())
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn permanent_and_temp_passwords_share_same_rate_limiter() {
        let path = temp_path("dual-pwd-rl");
        let dir = path.parent().unwrap();
        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();
        auth.set_password(None, "PermanentPass99").unwrap();
        let temp = auth.temp_password();

        assert!(auth.has_password());
        assert!(auth.has_any_password());
        assert_eq!(
            auth.verify_password_for_peer("peer-dual", "PermanentPass99"),
            Ok(())
        );
        assert_eq!(
            auth.verify_password_for_peer("peer-dual", &temp.to_ascii_uppercase()),
            Ok(())
        );

        // Exhaust rate limit with wrong attempts; both permanent and temp must then be rate-limited.
        for _ in 0..PASSWORD_RATE_LIMIT_MAX_FAILURES {
            assert_eq!(
                auth.verify_password_for_peer("peer-dual", "WrongAttempt99"),
                Err(PasswordVerifyError::PasswordRejected)
            );
        }
        assert_eq!(
            auth.verify_password_for_peer("peer-dual", "PermanentPass99"),
            Err(PasswordVerifyError::RateLimited)
        );
        assert_eq!(
            auth.verify_password_for_peer("peer-dual", &temp),
            Err(PasswordVerifyError::RateLimited)
        );
        // Another peer is unaffected and can use either password.
        assert_eq!(
            auth.verify_password_for_peer("peer-other", &temp),
            Ok(())
        );
        assert_eq!(
            auth.verify_password_for_peer("peer-other", "PermanentPass99"),
            Ok(())
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn temp_password_rotation_and_set_preserve_rate_limit_lockout() {
        let path = temp_path("temp-pwd-rl-preserve");
        let dir = path.parent().unwrap();
        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();

        for _ in 0..PASSWORD_RATE_LIMIT_MAX_FAILURES {
            assert_eq!(
                auth.verify_password_for_peer("peer-locked", "wrong99"),
                Err(PasswordVerifyError::PasswordRejected)
            );
        }
        let rotated = auth.rotate_temp_password();
        assert_eq!(
            auth.verify_password_for_peer("peer-locked", &rotated),
            Err(PasswordVerifyError::RateLimited)
        );
        let custom = auth.set_temp_password("abcd12").unwrap();
        assert_eq!(
            auth.verify_password_for_peer("peer-locked", &custom),
            Err(PasswordVerifyError::RateLimited)
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn temp_password_rotation_policy_and_expiry_work_as_configured() {
        let path = temp_path("temp-pwd-rotation");
        let dir = path.parent().unwrap().to_path_buf();
        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();
        assert_eq!(
            auth.temp_password_rotation_mode(),
            TempPasswordRotationMode::AfterUse
        );
        assert!(auth.should_rotate_temp_password_after_use());
        assert!(!auth.maybe_rotate_expired_temp_password());

        // Switching to Never disables both after-use and timed rotation.
        auth.set_temp_password_rotation(TempPasswordRotationMode::Never, None)
            .unwrap();
        assert!(!auth.should_rotate_temp_password_after_use());
        assert!(!auth.maybe_rotate_expired_temp_password());

        // Timed modes persist and rotate once elapsed.
        auth.set_temp_password_rotation(TempPasswordRotationMode::Every5Min, None)
            .unwrap();
        assert!(!auth.should_rotate_temp_password_after_use());
        assert!(!auth.maybe_rotate_expired_temp_password());

        auth.set_temp_password_rotation(TempPasswordRotationMode::CustomMinutes, Some(1))
            .unwrap();
        assert_eq!(auth.temp_password_rotation_minutes(), 1);
        let before = auth.temp_password();
        auth.state.temp_password_updated_at_epoch_secs = now_epoch_secs().saturating_sub(61);
        assert!(auth.maybe_rotate_expired_temp_password());
        assert_ne!(auth.temp_password(), before);

        // Reloading preserves the chosen rotation policy.
        let reloaded = DeviceAccessAuthority::open(path).unwrap();
        assert_eq!(
            reloaded.temp_password_rotation_mode(),
            TempPasswordRotationMode::CustomMinutes
        );
        assert_eq!(reloaded.temp_password_rotation_minutes(), 1);

        let _ = fs::remove_dir_all(dir);
    }
}
