//! Device access authority: host fingerprint, PIN/password state, invites,
//! owner approvals, and authorized client registry.

use crate::config::atomic_write;
use crate::shared_text::local_data_dir;
use anyhow::{bail, Result};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use uuid::Uuid;
use zeroize::Zeroizing;

pub const MAX_AUTHORIZED_DEVICES: usize = 128;
pub const PBKDF2_ITERATIONS: u32 = 100_000;
const PASSWORD_RATE_LIMIT_MAX_FAILURES: usize = 12;
const PASSWORD_RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
const INVITE_URL_BASE: &str = "https://blog.atipiu.org/piulink/join";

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
    invite_enabled: bool,
    #[serde(default)]
    invite_link: Option<String>,
    #[serde(default)]
    invitation_presentations: u64,
    #[serde(default)]
    devices: Vec<AuthorizedDevice>,
}

pub struct DeviceAccessAuthority {
    path: PathBuf,
    state: PersistedAuthorityState,
    session_password: Option<Zeroizing<String>>,
    failed_attempts: Mutex<VecDeque<Instant>>,
    pending_approval: Option<ApprovalRequest>,
    last_approval_decision: Option<(Uuid, bool)>,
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
        let state = if path.is_file() {
            let bytes = fs::read(&path)?;
            serde_json::from_slice(&bytes).map_err(|err| {
                anyhow::anyhow!(
                    "Corrupt device-access.json at {} (refusing to reset authority state): {err}",
                    path.display()
                )
            })?
        } else {
            let fresh = Self::fresh_state();
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            atomic_write(&path, &serde_json::to_vec_pretty(&fresh)?)?;
            fresh
        };
        Ok(Self {
            path,
            state,
            session_password: None,
            failed_attempts: Mutex::new(VecDeque::new()),
            pending_approval: None,
            last_approval_decision: None,
        })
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
            invite_enabled: false,
            invite_link: None,
            invitation_presentations: 0,
            devices: Vec::new(),
        }
    }

    fn persist(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(&self.state)?;
        atomic_write(&self.path, &bytes)
    }

    pub fn host_id(&self) -> Uuid {
        self.state.host_id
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

    /// Reload persisted authority state from disk so `DisplayCompanionServer`,
    /// `LocalAccessServer`, and CLI processes always share the latest password and devices.
    pub fn reload_from_disk(&mut self) {
        if let Ok(raw) = fs::read_to_string(&self.path) {
            if let Ok(parsed) = serde_json::from_str::<PersistedAuthorityState>(&raw) {
                self.state = parsed;
            }
        }
    }

    pub fn verify_password_checked(&self, candidate: &str) -> std::result::Result<(), String> {
        let (Some(salt), Some(expected)) = (&self.state.password_salt, &self.state.password_hash)
        else {
            return Err("No host password is configured.".to_string());
        };
        let now = Instant::now();
        {
            let mut attempts = self
                .failed_attempts
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            while let Some(&front) = attempts.front() {
                if now.saturating_duration_since(front) >= PASSWORD_RATE_LIMIT_WINDOW {
                    attempts.pop_front();
                } else {
                    break;
                }
            }
            if attempts.len() >= PASSWORD_RATE_LIMIT_MAX_FAILURES {
                return Err(
                    "Too many failed password attempts. Please wait 60 seconds and try again."
                        .to_string(),
                );
            }
        }

        let candidate_buf = Zeroizing::new(candidate.to_string());
        let actual = hash_password(salt, &candidate_buf);
        let matched: bool = actual.as_bytes().ct_eq(expected.as_bytes()).into();

        let mut attempts = self
            .failed_attempts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if matched {
            attempts.clear();
            Ok(())
        } else {
            attempts.push_back(Instant::now());
            Err("Host password is incorrect.".to_string())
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
                if let Err(msg) = self.verify_password_checked(current) {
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
        self.persist()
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
        self.persist()
    }

    pub fn clear_password(&mut self, current_password: Option<&str>) -> Result<()> {
        if self.has_password() {
            let Some(current) = current_password.filter(|p| !p.is_empty()) else {
                bail!("Current password is required.");
            };
            if let Err(msg) = self.verify_password_checked(current) {
                bail!("{msg}");
            }
        }
        self.state.password_salt = None;
        self.state.password_hash = None;
        self.session_password = None;
        self.persist()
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

    pub fn invitation_presentations(&self) -> u64 {
        self.state.invitation_presentations
    }

    pub fn enable_invite(&mut self) -> Result<String> {
        if !self.state.invite_enabled || self.state.invite_link.is_none() {
            self.rotate_invite()?;
        }
        Ok(self.state.invite_link.clone().unwrap_or_default())
    }

    pub fn rotate_invite(&mut self) -> Result<String> {
        let mut room_bytes = [0u8; 32];
        let mut secret_bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut room_bytes);
        rand::thread_rng().fill_bytes(&mut secret_bytes);
        let room_hex = hex_lower(&room_bytes);
        let secret_hex = hex_upper(&secret_bytes);
        // Canonical format matching `apps/windows-client/rust-client/src/devices/network.rs` `Invite::parse`:
        // `https://blog.atipiu.org/piulink/join#<64-lower-hex-room>.<uuid>.<64-upper-hex-fp>.<64-upper-hex-secret>.`
        let link = format!(
            "{INVITE_URL_BASE}#{room_hex}.{}.{}.{secret_hex}.",
            self.state.host_id, self.state.host_fingerprint
        );
        self.state.invite_enabled = true;
        self.state.invite_link = Some(link.clone());
        self.state.invitation_presentations = self.state.invitation_presentations.saturating_add(1);
        self.persist()?;
        Ok(link)
    }

    pub fn disable_invite(&mut self) -> Result<()> {
        self.state.invite_enabled = false;
        self.state.invite_link = None;
        self.persist()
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
        req
    }

    pub fn approve(&mut self, id: Uuid) -> bool {
        if self
            .pending_approval
            .as_ref()
            .is_some_and(|pending| pending.id == id)
        {
            self.pending_approval = None;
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
            .find(|d| d.fingerprint == fingerprint)
        else {
            return Ok(DeviceOutcome::Declined);
        };
        dev.trusted = trusted;
        self.persist()?;
        Ok(DeviceOutcome::Changed)
    }

    pub fn remove_device(&mut self, fingerprint: &str) -> Result<DeviceOutcome> {
        let before = self.state.devices.len();
        self.state.devices.retain(|d| d.fingerprint != fingerprint);
        if self.state.devices.len() == before {
            return Ok(DeviceOutcome::Declined);
        }
        self.persist()?;
        Ok(DeviceOutcome::Changed)
    }
}

pub fn is_valid_fingerprint(fp: &str) -> bool {
    fp.len() == 64
        && fp
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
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
    fn password_rate_limiter_blocks_after_twelve_failures() {
        let path = temp_path("ratelimit");
        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();
        auth.set_password(None, "CorrectPass99").unwrap();
        for _ in 0..PASSWORD_RATE_LIMIT_MAX_FAILURES {
            assert!(!auth.verify_password("WrongPass99"));
        }
        let err = auth.verify_password_checked("CorrectPass99").unwrap_err();
        assert!(err.contains("Too many failed password attempts"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn invite_link_matches_canonical_join_format() {
        let path = temp_path("invite");
        let mut auth = DeviceAccessAuthority::open(path.clone()).unwrap();
        let link = auth.enable_invite().unwrap();
        let fragment = link
            .strip_prefix("https://blog.atipiu.org/piulink/join#")
            .expect("invite link must use canonical join URL");
        let parts: Vec<&str> = fragment.splitn(5, '.').collect();
        assert_eq!(parts.len(), 5);
        assert_eq!(parts[0].len(), 64);
        assert!(parts[0].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert_eq!(parts[1], auth.host_id().to_string());
        assert_eq!(parts[2], auth.host_fingerprint());
        assert_eq!(parts[3].len(), 64);
        assert!(parts[3].bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b)));
        assert_eq!(parts[4], "");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
