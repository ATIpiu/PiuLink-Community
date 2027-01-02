//! XDG-compliant host state, atomic JSON persistence, 64-hex host fingerprint,
//! port validation, and paired device/transfer peer state.

use anyhow::{bail, Context, Result};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const DEFAULT_HTTP_PORT: u16 = 48989;
pub const MIN_CUSTOM_PORT: u16 = 1024;
pub const MAX_CUSTOM_PORT: u16 = 65514;
pub const COMPANION_PORT: u16 = 48011;
pub const FILE_TRANSFER_PORT: u16 = 48012;
pub const DEFAULT_SSH_PORT: u16 = 22;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DerivedPorts {
    pub http: u16,
    pub https: u16,
    pub admin: u16,
    pub rtsp: u16,
    pub video: u16,
    pub control: u16,
    pub audio: u16,
    pub companion: u16,
    pub file_transfer: u16,
}

impl DerivedPorts {
    pub fn from_http_port(http: u16) -> Self {
        Self {
            http,
            https: http.saturating_sub(5),
            admin: http.saturating_add(1),
            rtsp: http.saturating_add(21),
            video: http.saturating_add(9),
            control: http.saturating_add(10),
            audio: http.saturating_add(11),
            companion: COMPANION_PORT,
            file_transfer: FILE_TRANSFER_PORT,
        }
    }
}

/// Validates a custom HTTP port against the Linux Host port range (`1024..=65514`)
/// and ensures none of the Sunshine/stream derived ports collide with Companion (48011)
/// or File Transfer (48012).
pub fn is_valid_custom_port(port: u16) -> bool {
    if !(MIN_CUSTOM_PORT..=MAX_CUSTOM_PORT).contains(&port) {
        return false;
    }
    let p = port as i32;
    let derived = [p, p - 5, p + 1, p + 9, p + 10, p + 11, p + 21];
    !derived
        .iter()
        .any(|&d| d == COMPANION_PORT as i32 || d == FILE_TRANSFER_PORT as i32)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XdgPaths {
    pub data_dir: PathBuf,
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
    pub sunshine_dir: PathBuf,
    pub inbox_dir: PathBuf,
}

impl XdgPaths {
    /// Resolves Linux XDG directories (respecting `PIULINK_DATA`, `PIULINK_ENGINE_CONFIG`,
    /// `XDG_DATA_HOME`, `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, and `HOME`/`USERPROFILE`).
    ///
    /// Returns an error if `override_data_dir` is `None` and neither `HOME` nor `USERPROFILE`
    /// is set (never falls back to a shared `/tmp` directory).
    pub fn resolve(override_data_dir: Option<PathBuf>) -> Result<Self> {
        if let Some(dir) = override_data_dir {
            return Ok(Self::from_root(dir));
        }
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "HOME environment variable is not set; refusing to fall back to /tmp. Pass --data-dir explicitly."
                )
            })?;

        let data_dir = std::env::var_os("PIULINK_DATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let base = std::env::var_os("XDG_DATA_HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".local").join("share"));
                base.join("piulink-linux")
            });

        let config_dir = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .map(|p| p.join("piulink-linux"))
            .unwrap_or_else(|| data_dir.join("config"));

        let state_dir = std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .map(|p| p.join("piulink-linux"))
            .unwrap_or_else(|| data_dir.join("state"));

        let sunshine_dir = std::env::var_os("PIULINK_ENGINE_CONFIG")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.join("config").join("sunshine"));

        let inbox_dir = home.join("Downloads").join("PiuLink");

        Ok(Self {
            data_dir,
            config_dir,
            state_dir,
            sunshine_dir,
            inbox_dir,
        })
    }

    /// Creates an isolated XDG layout rooted under a single directory (useful for `--data-dir` and tests).
    pub fn from_root(root: PathBuf) -> Self {
        Self {
            config_dir: root.join("config"),
            state_dir: root.join("state"),
            sunshine_dir: root.join("config").join("sunshine"),
            inbox_dir: root.join("inbox"),
            data_dir: root,
        }
    }

    pub fn host_state_file(&self) -> PathBuf {
        self.data_dir.join("host-state.json")
    }

    pub fn host_cert_file(&self) -> PathBuf {
        self.data_dir.join("host-cert.pem")
    }

    pub fn host_key_file(&self) -> PathBuf {
        self.data_dir.join("host-key.pem")
    }

    pub fn stream_host_cert_file(&self) -> PathBuf {
        self.sunshine_dir.join("host.pem")
    }

    pub fn stream_host_key_file(&self) -> PathBuf {
        self.sunshine_dir.join("host-key.pem")
    }

    pub fn sunshine_conf_file(&self) -> PathBuf {
        let host_conf = self.sunshine_dir.join("host.conf");
        if host_conf.exists() {
            return host_conf;
        }
        let legacy_conf = self.sunshine_dir.join("sunshine.conf");
        // Publish only a complete regular file. Linking within the same directory
        // is atomic and cannot replace a concurrently-created canonical config.
        if fs::symlink_metadata(&legacy_conf).is_ok_and(|m| m.is_file()) {
            if fs::hard_link(&legacy_conf, &host_conf).is_err() && !host_conf.exists() {
                return legacy_conf;
            }
        }
        host_conf
    }

    pub fn display_journal_file(&self) -> PathBuf {
        self.state_dir.join("display-recovery.json")
    }

    pub fn microphone_state_file(&self) -> PathBuf {
        self.state_dir.join("microphone-state.json")
    }

    pub fn ssh_pending_file(&self) -> PathBuf {
        self.state_dir.join("ssh-pending.json")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedDevice {
    pub uuid: String,
    pub name: String,
    pub fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_key_fingerprint: Option<String>,
    pub trusted: bool,
    #[serde(default)]
    pub addresses: Vec<String>,
    #[serde(default)]
    pub transfer_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteState {
    pub enabled: bool,
    pub service_url: String,
    #[serde(default)]
    pub service_urls: Vec<String>,
    #[serde(default)]
    pub owner_token: Option<String>,
    #[serde(default)]
    pub last_link: Option<String>,
    #[serde(default)]
    pub warning_dismissed: bool,
}

impl InviteState {
    pub fn effective_service_urls(&self) -> Vec<String> {
        crate::invite::normalize_service_url_list(&self.service_urls, &self.service_url)
    }
}

impl Default for InviteState {
    fn default() -> Self {
        let service_urls = crate::invite::default_invite_services();
        let service_url = service_urls
            .first()
            .cloned()
            .unwrap_or_else(|| crate::invite::OFFICIAL_INVITE_SERVICE.to_string());
        Self {
            enabled: false,
            service_url,
            service_urls,
            owner_token: None,
            last_link: None,
            warning_dismissed: false,
        }
    }
}

fn generate_host_id() -> String {
    Uuid::new_v4().hyphenated().to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStateData {
    pub version: u32,
    #[serde(default = "generate_host_id")]
    pub host_id: String,
    pub host_fingerprint: String,
    pub custom_port: Option<u16>,
    pub active_port: Option<u16>,
    pub companion_port: u16,
    pub ssh_port: u16,
    pub allow_public_direct: bool,
    pub invite: InviteState,
    #[serde(default)]
    pub access_password_sha256: Option<String>,
    #[serde(default)]
    pub temp_password: Option<String>,
    #[serde(default)]
    pub temp_password_rotation_mode: TempPasswordRotationMode,
    #[serde(default = "default_temp_password_rotation_minutes")]
    pub temp_password_rotation_minutes: u32,
    #[serde(default)]
    pub temp_password_updated_at_epoch_secs: u64,
    #[serde(default)]
    pub devices: Vec<PairedDevice>,
    pub updated_at_epoch_secs: u64,
}

const TEMP_PASSWORD_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
const TEMP_PASSWORD_LEN: usize = 6;

/// Derives a deterministic 9-digit remote control code from `host_id`:
/// `100_000_000 + (u64_be(SHA256("piulink-remote-code-v1\n" + host_id.to_ascii_lowercase())[..8]) % 900_000_000)`.
pub fn derive_remote_code(host_id: &str) -> String {
    let digest = Sha256::digest(
        format!(
            "piulink-remote-code-v1\n{}",
            host_id.trim().to_ascii_lowercase()
        )
        .as_bytes(),
    );
    let mut buf = [0u8; 8];
    buf.copy_from_slice(&digest[..8]);
    let val = u64::from_be_bytes(buf);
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

/// Generates a random 6-character temporary access password from the unambiguous alphabet
/// `abcdefghjkmnpqrstuvwxyz23456789`.
pub fn generate_temp_password() -> String {
    let mut out = String::with_capacity(TEMP_PASSWORD_LEN);
    let mut rng = rand::rngs::OsRng;
    let alphabet_len = TEMP_PASSWORD_ALPHABET.len() as u32;
    let limit = (256u32 / alphabet_len) * alphabet_len;
    while out.len() < TEMP_PASSWORD_LEN {
        let mut byte = [0u8; 1];
        rng.fill_bytes(&mut byte);
        let b = byte[0] as u32;
        if b < limit {
            out.push(TEMP_PASSWORD_ALPHABET[(b % alphabet_len) as usize] as char);
        }
    }
    out
}

const ACCESS_PASSWORD_SCHEME: &str = "pbkdf2-sha256";
const ACCESS_PASSWORD_ITERATIONS: u32 = 100_000;
const ACCESS_PASSWORD_SALT_BYTES: usize = 16;
const ACCESS_PASSWORD_MAX_ITERATIONS: u32 = 5_000_000;

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;
    let mut k_pad = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let digest = Sha256::digest(key);
        k_pad[..32].copy_from_slice(&digest);
    } else {
        k_pad[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= k_pad[i];
        opad[i] ^= k_pad[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn pbkdf2_hmac_sha256_32(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut first = Vec::with_capacity(salt.len() + 4);
    first.extend_from_slice(salt);
    first.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac_sha256(password, &first);
    let mut t = u;
    for _ in 1..iterations {
        u = hmac_sha256(password, &u);
        for (ti, ui) in t.iter_mut().zip(u.iter()) {
            *ti ^= *ui;
        }
    }
    t
}

fn hex_encode_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn hex_decode(input: &str) -> Option<Vec<u8>> {
    if input.is_empty() || input.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(input.len() / 2);
    let bytes = input.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

fn ct_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn legacy_hash_access_password(password: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"piulink-access-password-v1:");
    hasher.update(password.as_bytes());
    hasher.finalize().into()
}

pub fn hash_access_password(password: &str) -> String {
    let mut salt = [0u8; ACCESS_PASSWORD_SALT_BYTES];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut salt);
    let dk = pbkdf2_hmac_sha256_32(password.as_bytes(), &salt, ACCESS_PASSWORD_ITERATIONS);
    format!(
        "{ACCESS_PASSWORD_SCHEME}${ACCESS_PASSWORD_ITERATIONS}${}${}",
        hex_encode_lower(&salt),
        hex_encode_lower(&dk)
    )
}

pub fn enroll_sunshine_paired_cert(
    sunshine_state_path: &Path,
    host_id: &str,
    uuid: &str,
    name: &str,
    cert_pem: &str,
) -> Result<()> {
    if let Some(parent) = sunshine_state_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let resolved_host_id = if host_id.trim().is_empty() {
        Uuid::new_v4().to_string()
    } else {
        host_id.trim().to_string()
    };
    let mut root_val: serde_json::Value = if sunshine_state_path.is_file() {
        fs::read_to_string(sunshine_state_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_else(|| serde_json::json!({ "root": { "uniqueid": resolved_host_id, "named_devices": [] } }))
    } else {
        serde_json::json!({ "root": { "uniqueid": resolved_host_id, "named_devices": [] } })
    };
    if !root_val["root"].is_object() {
        root_val["root"] = serde_json::json!({ "uniqueid": resolved_host_id, "named_devices": [] });
    }
    if root_val["root"]["uniqueid"]
        .as_str()
        .is_none_or(|s| s.trim().is_empty())
    {
        root_val["root"]["uniqueid"] = serde_json::json!(resolved_host_id);
    }
    if !root_val["root"]["named_devices"].is_array() {
        root_val["root"]["named_devices"] = serde_json::json!([]);
    }
    if let Some(arr) = root_val["root"]["named_devices"].as_array_mut() {
        if let Some(existing) = arr
            .iter_mut()
            .find(|e| e.get("cert").and_then(|v| v.as_str()) == Some(cert_pem))
        {
            existing["name"] = serde_json::json!(name);
            existing["enabled"] = serde_json::json!(true);
        } else {
            arr.push(serde_json::json!({
                "uuid": uuid,
                "name": name,
                "cert": cert_pem,
                "enabled": true,
            }));
        }
    }
    write_atomic_private(
        sunshine_state_path,
        serde_json::to_string_pretty(&root_val)?.as_bytes(),
    )?;
    Ok(())
}

pub fn remove_sunshine_paired_cert(
    sunshine_state_path: &Path,
    fingerprint: &str,
) -> Result<bool> {
    if !sunshine_state_path.is_file() {
        return Ok(false);
    }
    let raw = fs::read_to_string(sunshine_state_path)?;
    let Ok(mut root_val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(false);
    };
    let Some(arr) = root_val
        .get_mut("root")
        .and_then(|r| r.get_mut("named_devices"))
        .and_then(|d| d.as_array_mut())
    else {
        return Ok(false);
    };
    let needle = fingerprint.trim().to_ascii_uppercase();
    let before = arr.len();
    arr.retain(|entry| {
        let Some(pem) = entry.get("cert").and_then(|v| v.as_str()) else {
            return true;
        };
        let mut cursor = std::io::Cursor::new(pem.as_bytes());
        let Some(Ok(cert)) = rustls_pemfile::certs(&mut cursor).next() else {
            return true;
        };
        let cert_fp = compute_cert_sha256_fingerprint(cert.as_ref());
        if cert_fp.eq_ignore_ascii_case(&needle) {
            return false;
        }
        if let Ok(spki_fp) = compute_spki_sha256_fingerprint(cert.as_ref()) {
            if spki_fp.eq_ignore_ascii_case(&needle) {
                return false;
            }
        }
        true
    });
    if arr.len() == before {
        return Ok(false);
    }
    write_atomic_private(
        sunshine_state_path,
        serde_json::to_string_pretty(&root_val)?.as_bytes(),
    )?;
    Ok(true)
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
            Self::CustomMinutes => Some(custom_minutes.clamp(1, 1440) as u64 * 60),
        }
    }
}

fn default_temp_password_rotation_minutes() -> u32 {
    30
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordMatchKind {
    Permanent,
    Temporary,
}

impl HostStateData {
    pub fn new_random() -> Self {
        Self {
            version: 1,
            host_id: generate_host_id(),
            host_fingerprint: generate_host_fingerprint(),
            custom_port: None,
            active_port: None,
            companion_port: COMPANION_PORT,
            ssh_port: env_ssh_port(),
            allow_public_direct: true,
            invite: InviteState::default(),
            access_password_sha256: None,
            temp_password: Some(generate_temp_password()),
            temp_password_rotation_mode: TempPasswordRotationMode::AfterUse,
            temp_password_rotation_minutes: default_temp_password_rotation_minutes(),
            temp_password_updated_at_epoch_secs: now_epoch_secs(),
            devices: Vec::new(),
            updated_at_epoch_secs: now_epoch_secs(),
        }
    }

    pub fn has_any_password(&self) -> bool {
        self.access_password_sha256.is_some()
            || self
                .temp_password
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
    }

    pub fn remote_code(&self) -> String {
        derive_remote_code(&self.host_id)
    }

    fn verify_permanent_password(expected: &str, password: &str) -> bool {
        if let Some(rest) = expected.strip_prefix("pbkdf2-sha256$") {
            let mut parts = rest.split('$');
            let (Some(iter_s), Some(salt_hex), Some(dk_hex), None) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                return false;
            };
            let Ok(iterations) = iter_s.parse::<u32>() else {
                return false;
            };
            if !(1..=ACCESS_PASSWORD_MAX_ITERATIONS).contains(&iterations) {
                return false;
            }
            let (Some(salt), Some(expected_dk)) = (hex_decode(salt_hex), hex_decode(dk_hex))
            else {
                return false;
            };
            if salt.is_empty() || expected_dk.len() != 32 {
                return false;
            }
            let actual = pbkdf2_hmac_sha256_32(password.as_bytes(), &salt, iterations);
            return ct_eq_bytes(&actual, &expected_dk);
        }
        // Backward-compatible verification for legacy unsalted SHA-256 hex hashes.
        let Some(expected_bytes) = hex_decode(expected) else {
            return false;
        };
        if expected_bytes.len() != 32 {
            return false;
        }
        let actual = legacy_hash_access_password(password);
        ct_eq_bytes(&actual, &expected_bytes)
    }

    pub fn verify_access_password_kind(&self, password: &str) -> Option<PasswordMatchKind> {
        if let Some(expected) = self.access_password_sha256.as_deref() {
            if Self::verify_permanent_password(expected, password) {
                return Some(PasswordMatchKind::Permanent);
            }
        }
        if let Some(temp) = self.temp_password.as_deref() {
            let expected_norm = temp.trim().to_ascii_lowercase();
            let provided_norm = password.trim().to_ascii_lowercase();
            if !expected_norm.is_empty()
                && ct_eq_bytes(provided_norm.as_bytes(), expected_norm.as_bytes())
            {
                return Some(PasswordMatchKind::Temporary);
            }
        }
        None
    }

    pub fn should_rotate_temp_password_after_use(&self) -> bool {
        self.temp_password_rotation_mode == TempPasswordRotationMode::AfterUse
    }

    pub fn maybe_rotate_expired_temp_password(&mut self) -> bool {
        let Some(interval_secs) = self
            .temp_password_rotation_mode
            .interval_secs(self.temp_password_rotation_minutes)
        else {
            return false;
        };
        let now = now_epoch_secs();
        let last = self.temp_password_updated_at_epoch_secs;
        if last == 0 {
            self.temp_password_updated_at_epoch_secs = now;
            return true;
        }
        if now >= last.saturating_add(interval_secs) {
            let prev = self.temp_password.as_deref().unwrap_or("");
            let mut next = generate_temp_password();
            while next.eq_ignore_ascii_case(prev) {
                next = generate_temp_password();
            }
            self.temp_password = Some(next);
            self.temp_password_updated_at_epoch_secs = now;
            self.updated_at_epoch_secs = now;
            return true;
        }
        false
    }

    pub fn verify_access_password(&self, password: &str) -> bool {
        self.verify_access_password_kind(password).is_some()
    }

    pub fn configured_http_port(&self) -> u16 {
        self.custom_port
            .filter(|&p| is_valid_custom_port(p))
            .unwrap_or(DEFAULT_HTTP_PORT)
    }

    pub fn active_http_port(&self) -> u16 {
        self.active_port
            .filter(|&p| is_valid_custom_port(p))
            .unwrap_or_else(|| self.configured_http_port())
    }

    pub fn derived_ports(&self) -> DerivedPorts {
        DerivedPorts::from_http_port(self.configured_http_port())
    }

    pub fn restart_required(&self) -> bool {
        self.active_http_port() != self.configured_http_port()
    }
}

/// Persisted self-signed X.509 host certificate and private key (PEM, `0600`)
/// together with its canonical uppercase 64-hex SPKI SHA-256 fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostTlsIdentity {
    pub cert_pem: String,
    pub key_pem: String,
    pub cert_der: Vec<u8>,
    pub fingerprint: String,
}

/// Computes the canonical 64-character uppercase hex SHA-256 of an X.509 certificate's
/// DER-encoded SubjectPublicKeyInfo (SPKI).
pub fn compute_spki_sha256_fingerprint(cert_der: &[u8]) -> Result<String> {
    let (rem, cert) = x509_parser::parse_x509_certificate(cert_der)
        .map_err(|e| anyhow::anyhow!("parse X.509 certificate DER: {e}"))?;
    if !rem.is_empty() {
        bail!("trailing bytes after X.509 certificate DER");
    }
    let digest = Sha256::digest(cert.public_key().raw);
    Ok(encode_upper_hex(&digest))
}

/// Computes the 64-character uppercase hex SHA-256 of the full X.509 certificate DER.
pub fn compute_cert_sha256_fingerprint(cert_der: &[u8]) -> String {
    let digest = Sha256::digest(cert_der);
    encode_upper_hex(&digest)
}

/// Generates a fresh self-signed RSA-2048 X.509 host certificate + private key and computes
/// its canonical SPKI SHA-256 fingerprint.
///
/// Using RSA-2048 ensures the same identity can be shared across:
/// - TCP `48011` Companion/Device Access TLS + Marker `0x02` fingerprint
/// - TCP `48984` `piulink-stream-host` (`sunshine_dir/host.pem` / `host-key.pem`)
/// - P2P Direct Invite offer unwrapping (`RsaPrivateKey`) and `hostKey`
pub fn generate_host_tls_identity() -> Result<HostTlsIdentity> {
    use rsa::pkcs8::{EncodePrivateKey, LineEnding};
    use rsa::RsaPrivateKey;

    let mut rng = rand::thread_rng();
    let private_key =
        RsaPrivateKey::new(&mut rng, 2048).context("generate RSA-2048 host TLS key")?;
    let key_pem = private_key
        .to_pkcs8_pem(LineEnding::LF)
        .context("encode host RSA private key as PKCS#8 PEM")?
        .to_string();
    let rcgen_key =
        rcgen::KeyPair::from_pem(&key_pem).context("load host RSA private key into rcgen")?;
    let params = rcgen::CertificateParams::new(vec![
        "localhost".to_string(),
        "piulink-linux-host".to_string(),
        "127.0.0.1".to_string(),
    ])
    .context("prepare host X.509 certificate params")?;
    let cert = params
        .self_signed(&rcgen_key)
        .context("generate self-signed host X.509 certificate")?;
    let cert_der = cert.der().to_vec();
    let cert_pem = cert.pem();
    let fingerprint = compute_spki_sha256_fingerprint(&cert_der)?;
    Ok(HostTlsIdentity {
        cert_pem,
        key_pem,
        cert_der,
        fingerprint,
    })
}

pub fn try_load_host_tls_identity(cert_path: &Path, key_path: &Path) -> Result<HostTlsIdentity> {
    let cert_pem = fs::read_to_string(cert_path)
        .with_context(|| format!("read host cert PEM from {}", cert_path.display()))?;
    let key_pem = fs::read_to_string(key_path)
        .with_context(|| format!("read host key PEM from {}", key_path.display()))?;

    let mut cert_reader = std::io::Cursor::new(cert_pem.as_bytes());
    let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<std::result::Result<Vec<_>, _>>()
        .context("parse host cert PEM")?;
    let first_cert = certs
        .first()
        .ok_or_else(|| anyhow::anyhow!("no certificate found in {}", cert_path.display()))?;

    let mut key_reader = std::io::Cursor::new(key_pem.as_bytes());
    let key = rustls_pemfile::private_key(&mut key_reader)
        .context("parse host private key PEM")?
        .ok_or_else(|| anyhow::anyhow!("no private key found in {}", key_path.display()))?;

    #[allow(deprecated)]
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("configure TLS protocol versions while validating host identity")?
        .with_no_client_auth()
        .with_single_cert(certs.clone(), key)
        .context("validate host TLS certificate and private key match")?;

    let cert_der = first_cert.as_ref().to_vec();
    let fingerprint = compute_spki_sha256_fingerprint(&cert_der)?;
    Ok(HostTlsIdentity {
        cert_pem,
        key_pem,
        cert_der,
        fingerprint,
    })
}

/// Loads the persisted self-signed Host X.509 cert + private key from `paths`,
/// preferring `paths.stream_host_cert_file()` (`sunshine_dir/host.pem`) /
/// `paths.stream_host_key_file()` (`sunshine_dir/host-key.pem`) so TCP 48011,
/// TCP 48984 (`piulink-stream-host`), and Direct Invite always share one identity.
///
/// If missing or invalid, generates a fresh RSA-2048 identity and atomically
/// persists it (`0600` on Unix) to `sunshine_dir/host.pem` + `host-key.pem`
/// (and mirrors it to `host-cert.pem` + `host-key.pem` in `data_dir`).
pub fn load_or_create_host_tls_identity(paths: &XdgPaths) -> Result<HostTlsIdentity> {
    let stream_cert_path = paths.stream_host_cert_file();
    let stream_key_path = paths.stream_host_key_file();
    if stream_cert_path.exists() && stream_key_path.exists() {
        if let Ok(identity) = try_load_host_tls_identity(&stream_cert_path, &stream_key_path) {
            return Ok(identity);
        }
    }
    let identity = generate_host_tls_identity()?;
    // Persist into sunshine_dir first so piulink-stream-host loads the exact same cert on startup.
    let _ = write_atomic_private(&stream_cert_path, identity.cert_pem.as_bytes());
    let _ = write_atomic_private(&stream_key_path, identity.key_pem.as_bytes());
    write_atomic_private(&paths.host_cert_file(), identity.cert_pem.as_bytes())?;
    write_atomic_private(&paths.host_key_file(), identity.key_pem.as_bytes())?;
    Ok(identity)
}

/// Manages persistent Linux host state with atomic writes and private permissions.
#[derive(Debug, Clone)]
pub struct HostStateStore {
    paths: XdgPaths,
    data: HostStateData,
    tls_identity: HostTlsIdentity,
}

pub fn read_active_port(paths: &XdgPaths) -> Option<u16> {
    fs::read_to_string(paths.config_dir.join("active-port"))
        .ok()?.trim().parse::<u16>().ok()
        .filter(|p| is_valid_custom_port(*p))
}

impl HostStateStore {
    pub fn open(paths: XdgPaths) -> Result<Self> {
        let tls_identity = load_or_create_host_tls_identity(&paths)?;
        let file_path = paths.host_state_file();
        let mut needs_save = false;
        let mut data = if file_path.exists() {
            match fs::read_to_string(&file_path)
                .ok()
                .and_then(|raw| serde_json::from_str::<HostStateData>(&raw).ok())
            {
                Some(mut parsed) => {
                    let normalized_urls = crate::invite::normalize_service_url_list(
                        &parsed.invite.service_urls,
                        &parsed.invite.service_url,
                    );
                    let primary = normalized_urls
                        .first()
                        .cloned()
                        .unwrap_or_else(|| crate::invite::OFFICIAL_INVITE_SERVICE.to_string());
                    if parsed.invite.service_urls != normalized_urls
                        || parsed.invite.service_url != primary
                    {
                        parsed.invite.service_urls = normalized_urls;
                        parsed.invite.service_url = primary;
                        needs_save = true;
                    }
                    parsed
                }
                None => {
                    let ts = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let backup_path = file_path.with_extension(format!("corrupt.{ts}.bak"));
                    match fs::copy(&file_path, &backup_path) {
                        Ok(_) => eprintln!(
                            "Corrupted Linux host state JSON at {} backed up to {}; recovering defaults.",
                            file_path.display(),
                            backup_path.display()
                        ),
                        Err(err) => eprintln!(
                            "Ignoring corrupted Linux host state JSON at {} (backup failed: {err}); recovering defaults.",
                            file_path.display()
                        ),
                    }
                    needs_save = true;
                    HostStateData::new_random()
                }
            }
        } else {
            needs_save = true;
            HostStateData::new_random()
        };

        if Uuid::parse_str(&data.host_id).is_err() {
            data.host_id = generate_host_id();
            needs_save = true;
        }
        if data.host_fingerprint != tls_identity.fingerprint {
            data.host_fingerprint = tls_identity.fingerprint.clone();
            if data.invite.enabled {
                if let Some(ref owner_token) = data.invite.owner_token {
                    if let Ok(link) = crate::invite::format_invite_link_with_host_key(
                        &data.host_id,
                        owner_token,
                        &data.invite.service_url,
                        &data.host_fingerprint,
                    ) {
                        data.invite.last_link = Some(link);
                    }
                }
            }
            needs_save = true;
        }
        if data
            .temp_password
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
        {
            data.temp_password = Some(generate_temp_password());
            needs_save = true;
        }
        if !data.has_any_password() {
            if data.allow_public_direct {
                data.allow_public_direct = false;
                needs_save = true;
            }
            if data.invite.enabled {
                data.invite.enabled = false;
                needs_save = true;
            }
            if data.invite.last_link.is_some() {
                data.invite.last_link = None;
                needs_save = true;
            }
        }

        let store = Self {
            paths,
            data,
            tls_identity,
        };
        if needs_save {
            store.save()?;
        }
        Ok(store)
    }

    pub fn load(paths: XdgPaths) -> Result<Self> {
        Self::open(paths)
    }

    pub fn rotate_temp_password(&mut self) -> Result<String> {
        let prev = self.data.temp_password.as_deref().unwrap_or("");
        let mut next = generate_temp_password();
        while next.eq_ignore_ascii_case(prev) {
            next = generate_temp_password();
        }
        self.data.temp_password = Some(next.clone());
        self.data.temp_password_updated_at_epoch_secs = now_epoch_secs();
        self.save()?;
        Ok(next)
    }

    pub fn set_temp_password(&mut self, custom: &str) -> Result<String> {
        let trimmed = custom.trim();
        if trimmed.len() < 4 || trimmed.len() > 32 {
            bail!("临时密码长度需在 4 到 32 个字符之间。");
        }
        if trimmed.chars().any(|c| c.is_control()) {
            bail!("临时密码不能包含控制字符。");
        }
        self.data.temp_password = Some(trimmed.to_string());
        self.data.temp_password_updated_at_epoch_secs = now_epoch_secs();
        self.save()?;
        Ok(trimmed.to_string())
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
            self.data.temp_password_rotation_minutes = mins;
        } else if self.data.temp_password_rotation_minutes == 0 {
            self.data.temp_password_rotation_minutes = default_temp_password_rotation_minutes();
        }
        self.data.temp_password_rotation_mode = mode;
        if mode
            .interval_secs(self.data.temp_password_rotation_minutes)
            .is_some()
        {
            self.data.temp_password_updated_at_epoch_secs = now_epoch_secs();
        }
        self.save()?;
        Ok(())
    }

    pub fn tls_identity(&self) -> &HostTlsIdentity {
        &self.tls_identity
    }

    pub fn paired_fingerprints(&self) -> Vec<String> {
        self.data
            .devices
            .iter()
            .filter(|d| d.trusted && is_valid_fingerprint(&d.fingerprint))
            .map(|d| d.fingerprint.to_ascii_uppercase())
            .collect()
    }

    pub fn running_http_port(&self) -> u16 {
        read_active_port(&self.paths).unwrap_or_else(|| self.data.active_http_port())
    }

    pub fn paths(&self) -> &XdgPaths {
        &self.paths
    }

    pub fn data(&self) -> &HostStateData {
        &self.data
    }

    pub fn data_mut(&mut self) -> &mut HostStateData {
        &mut self.data
    }

    pub fn host_fingerprint(&self) -> &str {
        &self.data.host_fingerprint
    }

    pub fn host_id(&self) -> &str {
        &self.data.host_id
    }

    pub fn set_access_password_hash(&mut self, hash: Option<String>) -> Result<()> {
        self.data.access_password_sha256 = hash;
        for dev in &mut self.data.devices {
            dev.transfer_token = None;
        }
        let mut revoked_sunshine_fps: Vec<String> = Vec::new();
        if self.data.access_password_sha256.is_none() {
            // Permanent password cleared: revoke all permanently trusted devices.
            for dev in &mut self.data.devices {
                if dev.trusted {
                    dev.trusted = false;
                    revoked_sunshine_fps.push(dev.fingerprint.clone());
                }
            }
        }
        if !self.data.has_any_password() {
            self.data.allow_public_direct = false;
            self.data.invite.enabled = false;
            self.data.invite.last_link = None;
        } else {
            self.data.allow_public_direct = true;
        }
        self.save()?;
        let ss_path = self.paths.sunshine_dir.join("state.json");
        for fp in revoked_sunshine_fps {
            let _ = remove_sunshine_paired_cert(&ss_path, &fp);
        }
        Ok(())
    }

    pub fn set_custom_port(&mut self, port: Option<u16>) -> Result<()> {
        if let Some(p) = port {
            if !is_valid_custom_port(p) {
                bail!(
                    "Port must be between {MIN_CUSTOM_PORT} and {MAX_CUSTOM_PORT} and must not overlap PiuLink service ports ({COMPANION_PORT}/{FILE_TRANSFER_PORT})."
                );
            }
        }
        self.data.custom_port = port;
        self.save()
    }

    pub fn set_active_port(&mut self, port: Option<u16>) -> Result<()> {
        if let Some(p) = port {
            if !is_valid_custom_port(p) {
                bail!("Invalid active port: {p}");
            }
        }
        self.data.active_port = port;
        self.save()
    }

    pub fn set_allow_public_direct(&mut self, enabled: bool) -> Result<()> {
        if enabled && !self.data.has_any_password() {
            bail!("Set a host access password before enabling public direct connections.");
        }
        self.data.allow_public_direct = enabled;
        if !enabled {
            self.data.invite.enabled = false;
            self.data.invite.last_link = None;
        }
        self.save()
    }

    pub fn set_device_trusted(&mut self, fingerprint: &str, trusted: bool) -> Result<bool> {
        if trusted && self.data.access_password_sha256.is_none() {
            bail!("Cannot trust a device while no permanent host access password is configured.");
        }
        let needle = fingerprint.trim().to_ascii_uppercase();
        if let Some(existing) = self
            .data
            .devices
            .iter_mut()
            .find(|d| d.fingerprint.eq_ignore_ascii_case(&needle))
        {
            existing.trusted = trusted;
            if !trusted {
                existing.transfer_token = None;
            }
            self.save()?;
            if !trusted {
                let _ = remove_sunshine_paired_cert(
                    &self.paths.sunshine_dir.join("state.json"),
                    &needle,
                );
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn upsert_device(&mut self, mut device: PairedDevice) -> Result<()> {
        device.fingerprint = device.fingerprint.trim().to_ascii_uppercase();
        if !is_valid_fingerprint(&device.fingerprint) {
            bail!("Invalid 64-hex device fingerprint");
        }
        device.access_key_fingerprint = device
            .access_key_fingerprint
            .take()
            .map(|k| k.trim().to_ascii_uppercase())
            .filter(|k| is_valid_fingerprint(k));
        if device.trusted && self.data.access_password_sha256.is_none() {
            device.trusted = false;
        }
        let key_fp = device.access_key_fingerprint.clone();
        let mut old_cert_fp: Option<String> = None;
        if let Some(existing) = self.data.devices.iter_mut().find(|d| {
            d.fingerprint == device.fingerprint
                || key_fp.as_deref().is_some_and(|k| {
                    d.access_key_fingerprint
                        .as_deref()
                        .is_some_and(|ek| ek.eq_ignore_ascii_case(k))
                })
        }) {
            if !existing.fingerprint.eq_ignore_ascii_case(&device.fingerprint) {
                old_cert_fp = Some(existing.fingerprint.clone());
            }
            *existing = device;
        } else {
            // Never revoke an existing paired device merely because a new client
            // advertises the same human-readable device name.
            self.data.devices.push(device);
        }
        self.save()?;
        if let Some(old_fp) = old_cert_fp {
            let _ = remove_sunshine_paired_cert(
                &self.paths.sunshine_dir.join("state.json"),
                &old_fp,
            );
        }
        Ok(())
    }

    pub fn remove_device(&mut self, fingerprint: &str) -> Result<bool> {
        let needle = fingerprint.trim().to_ascii_uppercase();
        let before = self.data.devices.len();
        self.data
            .devices
            .retain(|d| !d.fingerprint.eq_ignore_ascii_case(&needle));
        let removed_from_state = self.data.devices.len() != before;
        if removed_from_state {
            self.save()?;
        }
        let removed_from_sunshine =
            remove_sunshine_paired_cert(&self.paths.sunshine_dir.join("state.json"), &needle)?;
        Ok(removed_from_state || removed_from_sunshine)
    }

    pub fn save(&self) -> Result<()> {
        let mut snapshot = self.data.clone();
        snapshot.updated_at_epoch_secs = now_epoch_secs();
        let json = serde_json::to_vec_pretty(&snapshot).context("serialize host state")?;
        write_atomic_private(&self.paths.host_state_file(), &json)
    }
}

/// Generates a 64-character uppercase hexadecimal SHA-256 fingerprint.
pub fn generate_host_fingerprint() -> String {
    let mut seed = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut seed);
    let digest = Sha256::digest(seed);
    encode_upper_hex(&digest)
}

pub fn is_valid_fingerprint(fp: &str) -> bool {
    fp.len() == 64 && fp.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn encode_upper_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn env_ssh_port() -> u16 {
    std::env::var("PIULINK_SSH_PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or(DEFAULT_SSH_PORT)
}

/// Writes `data` to `path` atomically (temp file in the same directory + rename)
/// with mode `0600` on Unix systems.
pub fn write_atomic_private(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            if let Ok(meta) = fs::symlink_metadata(parent) {
                if meta.file_type().is_symlink() {
                    bail!(
                        "Refusing to write into symlinked parent directory {}",
                        parent.display()
                    );
                }
            }
            fs::create_dir_all(parent)
                .with_context(|| format!("create parent dir {}", parent.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let meta = fs::symlink_metadata(parent)
                    .with_context(|| format!("stat parent dir {}", parent.display()))?;
                if meta.file_type().is_symlink() {
                    bail!(
                        "Refusing to set permissions on symlinked parent directory {}",
                        parent.display()
                    );
                }
                fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
                    .with_context(|| format!("chmod 0700 parent dir {}", parent.display()))?;
            }
        }
    }

    let tmp_name = format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("piulink"),
        Uuid::new_v4().simple()
    );
    let tmp_path = path.with_file_name(tmp_name);

    let write_res = (|| -> Result<()> {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp_path)
            .with_context(|| format!("create temp file {}", tmp_path.display()))?;
        file.write_all(data)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    // On Windows `fs::rename` fails if destination exists, so remove if present.
    #[cfg(windows)]
    if path.exists() {
        let _ = fs::remove_file(path);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| format!("rename {} -> {}", tmp_path.display(), path.display()));
    }
    Ok(())
}

/// Resolves the persistent host log path (`~/.local/share/piulink/logs/host.log`).
pub fn resolve_host_log_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local").join("share"))
        })?;
    Some(base.join("piulink").join("logs").join("host.log"))
}

/// Opens `~/.local/share/piulink/logs/host.log` for appending, creating parent directories.
pub fn open_host_log_append() -> Option<fs::File> {
    let path = resolve_host_log_path()?;
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()
}

/// Appends a single timestamped line to `~/.local/share/piulink/logs/host.log`.
pub fn append_host_log(line: &str) {
    if let Some(mut file) = open_host_log_append() {
        let ts = now_epoch_secs();
        let _ = writeln!(file, "[{ts}] {line}");
    }
}

/// Read-only reload of trusted paired fingerprints from `host-state.json`
/// without mutating or regenerating files on disk.
pub fn load_paired_fingerprints_from_file(path: &Path) -> Result<Vec<String>> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("read Linux host state from {}", path.display()))?;
    let data: HostStateData = serde_json::from_str(&raw)
        .with_context(|| format!("parse Linux host state JSON from {}", path.display()))?;
    Ok(data
        .devices
        .iter()
        .filter(|d| d.trusted && is_valid_fingerprint(&d.fingerprint))
        .map(|d| d.fingerprint.to_ascii_uppercase())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_or_create_regenerates_mismatched_and_corrupt_cert_key_pairs() {
        let dir = std::env::temp_dir().join(format!("piulink-tls-regen-{}", Uuid::new_v4()));
        let paths = XdgPaths::from_root(dir.clone());
        let id1 = generate_host_tls_identity().unwrap();
        let id2 = generate_host_tls_identity().unwrap();

        // Write mismatched cert (from id1) + key (from id2) to stream_host paths.
        write_atomic_private(&paths.stream_host_cert_file(), id1.cert_pem.as_bytes()).unwrap();
        write_atomic_private(&paths.stream_host_key_file(), id2.key_pem.as_bytes()).unwrap();

        let recovered = load_or_create_host_tls_identity(&paths).unwrap();
        assert_ne!(recovered.fingerprint, id1.fingerprint);
        assert_ne!(recovered.fingerprint, id2.fingerprint);
        // Reloading the regenerated pair must succeed and stay stable.
        let reloaded = load_or_create_host_tls_identity(&paths).unwrap();
        assert_eq!(reloaded.fingerprint, recovered.fingerprint);

        // Now corrupt the key DER inside valid PEM armor.
        let corrupt_key = "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n";
        write_atomic_private(&paths.stream_host_key_file(), corrupt_key.as_bytes()).unwrap();
        let recovered2 = load_or_create_host_tls_identity(&paths).unwrap();
        assert_ne!(recovered2.fingerprint, recovered.fingerprint);

        // If stream_host host.pem/host-key.pem exist and are valid, they take precedence over host-cert.pem.
        write_atomic_private(&paths.host_cert_file(), id1.cert_pem.as_bytes()).unwrap();
        write_atomic_private(&paths.host_key_file(), id1.key_pem.as_bytes()).unwrap();
        let preferred = load_or_create_host_tls_identity(&paths).unwrap();
        assert_eq!(preferred.fingerprint, recovered2.fingerprint);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_paired_fingerprints_from_file_tracks_trust_changes() {
        let dir = std::env::temp_dir().join(format!("piulink-fp-reload-{}", Uuid::new_v4()));
        let paths = XdgPaths::from_root(dir.clone());
        let mut store = HostStateStore::open(paths.clone()).unwrap();
        let fp = "A".repeat(64);
        store.data_mut().devices.push(PairedDevice {
            uuid: "dev-1".to_string(),
            name: "Laptop".to_string(),
            fingerprint: fp.clone(),
            access_key_fingerprint: None,
            trusted: true,
            addresses: Vec::new(),
            transfer_token: None,
        });
        store.save().unwrap();
        assert_eq!(
            load_paired_fingerprints_from_file(&paths.host_state_file()).unwrap(),
            vec![fp.clone()]
        );

        // Revoking trust must be reflected on read-only reload.
        store.data_mut().devices[0].trusted = false;
        store.save().unwrap();
        assert!(
            load_paired_fingerprints_from_file(&paths.host_state_file())
                .unwrap()
                .is_empty()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_device_cleans_both_host_state_and_sunshine_state_json() {
        let dir = std::env::temp_dir().join(format!("piulink-rm-dev-{}", Uuid::new_v4()));
        let paths = XdgPaths::from_root(dir.clone());
        let mut store = HostStateStore::open(paths.clone()).unwrap();
        let client_a = generate_host_tls_identity().unwrap();
        let client_b = generate_host_tls_identity().unwrap();
        let fp_a = compute_cert_sha256_fingerprint(&client_a.cert_der);
        let fp_b = compute_cert_sha256_fingerprint(&client_b.cert_der);

        let ss_path = paths.sunshine_dir.join("state.json");
        enroll_sunshine_paired_cert(&ss_path, store.host_id(), "uuid-a", "Phone A", &client_a.cert_pem).unwrap();
        enroll_sunshine_paired_cert(&ss_path, store.host_id(), "uuid-b", "Phone B", &client_b.cert_pem).unwrap();

        store
            .set_access_password_hash(Some(hash_access_password("SecretPass123")))
            .unwrap();
        store
            .upsert_device(PairedDevice {
                uuid: "uuid-a".to_string(),
                name: "Phone A".to_string(),
                fingerprint: fp_a.clone(),
                access_key_fingerprint: None,
                trusted: true,
                addresses: Vec::new(),
                transfer_token: None,
            })
            .unwrap();
        store
            .upsert_device(PairedDevice {
                uuid: "uuid-b".to_string(),
                name: "Phone B".to_string(),
                fingerprint: fp_b.clone(),
                access_key_fingerprint: None,
                trusted: false,
                addresses: Vec::new(),
                transfer_token: None,
            })
            .unwrap();

        assert!(store.remove_device(&fp_a).unwrap());
        assert_eq!(store.data().devices.len(), 1);
        assert_eq!(store.data().devices[0].fingerprint, fp_b);

        let ss_after: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&ss_path).unwrap()).unwrap();
        assert_eq!(ss_after["root"]["uniqueid"], store.host_id());
        let named = ss_after["root"]["named_devices"].as_array().unwrap();
        assert_eq!(named.len(), 1);
        assert_eq!(named[0]["uuid"], "uuid-b");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn upsert_device_deduplicates_by_access_key_and_revokes_old_sunshine_cert() {
        let dir = std::env::temp_dir().join(format!("piulink-key-dedup-{}", Uuid::new_v4()));
        let paths = XdgPaths::from_root(dir.clone());
        let mut store = HostStateStore::open(paths.clone()).unwrap();
        let cert_old = generate_host_tls_identity().unwrap();
        let cert_new = generate_host_tls_identity().unwrap();
        let fp_old = compute_cert_sha256_fingerprint(&cert_old.cert_der);
        let fp_new = compute_cert_sha256_fingerprint(&cert_new.cert_der);
        let access_key_fp = "C".repeat(64);
        let ss_path = paths.sunshine_dir.join("state.json");

        enroll_sunshine_paired_cert(&ss_path, store.host_id(), "uuid-1", "Phone", &cert_old.cert_pem).unwrap();
        store
            .upsert_device(PairedDevice {
                uuid: "uuid-1".to_string(),
                name: "Phone".to_string(),
                fingerprint: fp_old,
                access_key_fingerprint: Some(access_key_fp.clone()),
                trusted: false,
                addresses: Vec::new(),
                transfer_token: None,
            })
            .unwrap();

        enroll_sunshine_paired_cert(&ss_path, store.host_id(), "uuid-2", "Phone", &cert_new.cert_pem).unwrap();
        store
            .upsert_device(PairedDevice {
                uuid: "uuid-2".to_string(),
                name: "Phone".to_string(),
                fingerprint: fp_new.clone(),
                access_key_fingerprint: Some(access_key_fp),
                trusted: false,
                addresses: Vec::new(),
                transfer_token: None,
            })
            .unwrap();

        assert_eq!(store.data().devices.len(), 1);
        assert_eq!(store.data().devices[0].fingerprint, fp_new);
        let ss_after: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&ss_path).unwrap()).unwrap();
        assert_eq!(ss_after["root"]["named_devices"].as_array().unwrap().len(), 1);
        assert_eq!(ss_after["root"]["named_devices"][0]["uuid"], "uuid-2");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remote_code_and_dual_password_verification() {
        let dir = std::env::temp_dir().join(format!("piulink-remote-code-{}", Uuid::new_v4()));
        let paths = XdgPaths::from_root(dir.clone());
        let mut store = HostStateStore::open(paths).unwrap();

        // Deterministic 9-digit remote code matching piulink-tunnel formula.
        let code1 = derive_remote_code("550e8400-e29b-41d4-a716-446655440000");
        let code2 = derive_remote_code("  550E8400-E29B-41D4-A716-446655440000  ");
        assert_eq!(code1, code2);
        assert_eq!(code1.len(), 9);
        assert!(code1.bytes().all(|b| b.is_ascii_digit()));
        assert!((b'1'..=b'9').contains(&code1.as_bytes()[0]));
        assert_eq!(
            format_remote_code(&code1),
            format!("{} {} {}", &code1[0..3], &code1[3..6], &code1[6..9])
        );

        // Auto-initialized 6-char temp password from unambiguous alphabet.
        let initial_temp = store
            .data()
            .temp_password
            .clone()
            .expect("temp_password should be auto-initialized");
        assert_eq!(initial_temp.len(), 6);
        assert!(initial_temp
            .bytes()
            .all(|b| TEMP_PASSWORD_ALPHABET.contains(&b)));
        assert!(store.data().has_any_password());
        assert!(store.data().verify_access_password(&initial_temp));
        assert!(store
            .data()
            .verify_access_password(&format!("  {}  ", initial_temp.to_ascii_uppercase())));
        assert!(!store.data().verify_access_password("wrongpw"));

        // Permanent password works alongside temp password.
        store
            .set_access_password_hash(Some(hash_access_password("PermanentPass2026!")))
            .unwrap();
        assert!(store.data().verify_access_password("PermanentPass2026!"));
        assert!(store.data().verify_access_password(&initial_temp));

        // Rotating temp password invalidates the old temp password while keeping permanent password.
        let rotated = store.rotate_temp_password().unwrap();
        assert_eq!(rotated.len(), 6);
        assert!(store.data().verify_access_password(&rotated));
        assert!(store.data().verify_access_password("PermanentPass2026!"));
        if rotated != initial_temp {
            assert!(!store.data().verify_access_password(&initial_temp));
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
