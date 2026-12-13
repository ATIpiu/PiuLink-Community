//! OpenSSH `authorized_keys` CRUD, pure-Rust SHA-256 key fingerprinting,
//! and pending SSH authorization approval state.

use crate::host_state::{now_epoch_secs, write_atomic_private};
use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
const O_NOFOLLOW: i32 = 0o100000;
#[cfg(all(
    target_os = "linux",
    not(any(target_arch = "aarch64", target_arch = "arm"))
))]
const O_NOFOLLOW: i32 = 0o400000;
#[cfg(target_os = "macos")]
const O_NOFOLLOW: i32 = 0x0100;
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
const O_NOFOLLOW: i32 = 0x0100;

pub const PENDING_TTL_SECS: u64 = 104;

const ALLOWED_KEY_TYPES: &[&str] = &[
    "ssh-ed25519",
    "ssh-rsa",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshApprovalRequest {
    pub id: String,
    pub device: String,
    pub address: String,
    pub fingerprint: String,
    pub key: String,
    pub expires_at_epoch_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorizedKeyEntry {
    pub key_type: String,
    pub fingerprint: String,
    pub comment: Option<String>,
    pub raw_line: String,
}

/// Validates an OpenSSH public key line and computes its standard `SHA256:<base64>`
/// fingerprint in pure Rust (identical to `ssh-keygen -l -E sha256`).
pub fn compute_openssh_fingerprint(public_key: &str) -> Result<String> {
    let trimmed = public_key.trim();
    if trimmed.len() < 32 || trimmed.len() > 2048 {
        bail!("Invalid SSH public key length.");
    }
    if trimmed.chars().any(|c| c.is_control()) {
        bail!("SSH public key contains control characters.");
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if parts.len() < 2 || parts.len() > 3 {
        bail!("Invalid OpenSSH public key format.");
    }
    let key_type = parts[0];
    if !ALLOWED_KEY_TYPES.contains(&key_type) {
        bail!("Unsupported OpenSSH public key type: {key_type}");
    }
    let key_blob = STANDARD
        .decode(parts[1])
        .context("Invalid base64 key blob in OpenSSH public key")?;
    if key_blob.len() < 16 {
        bail!("Decoded OpenSSH key blob is too short.");
    }
    // Validate RFC 4253 inner key-type length-prefixed string inside the decoded key blob.
    let inner_len = u32::from_be_bytes([key_blob[0], key_blob[1], key_blob[2], key_blob[3]]) as usize;
    if inner_len == 0 || key_blob.len() <= 4 + inner_len {
        bail!("Malformed RFC 4253 key blob header.");
    }
    let inner_type = std::str::from_utf8(&key_blob[4..4 + inner_len])
        .context("Invalid UTF-8 key type inside OpenSSH key blob")?;
    if inner_type != key_type {
        bail!("OpenSSH key type mismatch: outer '{key_type}' != inner '{inner_type}'");
    }
    if let Some(comment) = parts.get(2) {
        if comment.len() > 80
            || !comment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '@' | '.' | '+'))
        {
            bail!("Invalid OpenSSH key comment.");
        }
    }
    let digest = Sha256::digest(&key_blob);
    Ok(format!("SHA256:{}", STANDARD_NO_PAD.encode(digest)))
}

#[derive(Debug, Clone)]
pub struct SshApprovalManager {
    pending_path: PathBuf,
    authorized_keys_path: PathBuf,
}

impl SshApprovalManager {
    pub fn new(pending_path: PathBuf, authorized_keys_path: PathBuf) -> Self {
        Self {
            pending_path,
            authorized_keys_path,
        }
    }

    pub fn default_authorized_keys_path() -> Result<PathBuf> {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "HOME environment variable is not set; refusing to fall back to /tmp for authorized_keys."
                )
            })?;
        Ok(home.join(".ssh").join("authorized_keys"))
    }

    pub fn pending_path(&self) -> &Path {
        &self.pending_path
    }

    pub fn authorized_keys_path(&self) -> &Path {
        &self.authorized_keys_path
    }

    /// Creates and persists a pending SSH approval request.
    pub fn create_request(
        &self,
        public_key: &str,
        device: &str,
        address: &str,
    ) -> Result<SshApprovalRequest> {
        let device = device.trim();
        if device.is_empty() || device.len() > 80 || device.chars().any(|c| c.is_control()) {
            bail!("Invalid device name.");
        }
        let key = public_key.trim().to_string();
        let fingerprint = compute_openssh_fingerprint(&key)?;
        let req = SshApprovalRequest {
            id: Uuid::new_v4().simple().to_string(),
            device: device.to_string(),
            address: address.trim().to_string(),
            fingerprint,
            key,
            expires_at_epoch_secs: now_epoch_secs() + PENDING_TTL_SECS,
        };
        let bytes = serde_json::to_vec_pretty(&req).context("serialize pending SSH request")?;
        write_atomic_private(&self.pending_path, &bytes)?;
        Ok(req)
    }

    /// Loads the currently pending request if it exists and has not expired.
    pub fn pending(&self) -> Option<SshApprovalRequest> {
        let raw = fs::read_to_string(&self.pending_path).ok()?;
        let req: SshApprovalRequest = serde_json::from_str(&raw).ok()?;
        if req.expires_at_epoch_secs > now_epoch_secs() {
            Some(req)
        } else {
            None
        }
    }

    /// Approves the pending request matching `(id, fingerprint)` and writes its key
    /// to `authorized_keys`.
    pub fn approve(&self, id: &str, fingerprint: &str) -> Result<AuthorizedKeyEntry> {
        let Some(req) = self.pending() else {
            bail!("No active pending SSH request.");
        };
        if req.id != id || req.fingerprint != fingerprint {
            bail!("The pending SSH request or fingerprint does not match.");
        }
        let recomputed = compute_openssh_fingerprint(&req.key)?;
        if recomputed != fingerprint {
            bail!("Recomputed SSH fingerprint mismatch.");
        }
        let entry = self.add_authorized_key(&req.key)?;
        let _ = fs::remove_file(&self.pending_path);
        Ok(entry)
    }

    pub fn reject_pending(&self) -> Result<bool> {
        if self.pending_path.exists() {
            fs::remove_file(&self.pending_path)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn ensure_safe_authorized_keys_paths(&self) -> Result<()> {
        if let Some(parent) = self.authorized_keys_path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Ok(meta) = fs::symlink_metadata(parent) {
                    if meta.file_type().is_symlink() {
                        bail!(
                            "Refusing to access authorized_keys because parent directory {} is a symbolic link.",
                            parent.display()
                        );
                    }
                }
            }
        }
        if let Ok(meta) = fs::symlink_metadata(&self.authorized_keys_path) {
            if meta.file_type().is_symlink() {
                bail!("Refusing to modify authorized_keys because it is a symbolic link.");
            }
        }
        Ok(())
    }

    fn read_authorized_keys_nofollow(&self) -> Result<Option<String>> {
        self.ensure_safe_authorized_keys_paths()?;
        let mut opts = fs::OpenOptions::new();
        opts.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(O_NOFOLLOW);
        }
        match opts.open(&self.authorized_keys_path) {
            Ok(mut file) => {
                let mut content = String::new();
                file.read_to_string(&mut content).with_context(|| {
                    format!(
                        "read authorized_keys at {}",
                        self.authorized_keys_path.display()
                    )
                })?;
                Ok(Some(content))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err).with_context(|| {
                format!(
                    "open authorized_keys at {}",
                    self.authorized_keys_path.display()
                )
            }),
        }
    }

    /// Lists all valid OpenSSH keys currently in `authorized_keys`.
    pub fn list_authorized_keys(&self) -> Result<Vec<AuthorizedKeyEntry>> {
        let Some(content) = self.read_authorized_keys_nofollow()? else {
            return Ok(Vec::new());
        };
        let mut entries = Vec::new();
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Ok(fp) = compute_openssh_fingerprint(trimmed) {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                entries.push(AuthorizedKeyEntry {
                    key_type: parts[0].to_string(),
                    fingerprint: fp,
                    comment: parts.get(2).map(|s| (*s).to_string()),
                    raw_line: trimmed.to_string(),
                });
            }
        }
        Ok(entries)
    }

    /// Idempotently adds an OpenSSH public key to `authorized_keys` (rejecting symlinks
    /// and deduplicating by key fingerprint/blob).
    pub fn add_authorized_key(&self, public_key: &str) -> Result<AuthorizedKeyEntry> {
        let trimmed = public_key.trim();
        let fingerprint = compute_openssh_fingerprint(trimmed)?;
        let existing = self.read_authorized_keys_nofollow()?.unwrap_or_default();

        let already_present = existing.lines().any(|l| {
            let lt = l.trim();
            !lt.is_empty()
                && !lt.starts_with('#')
                && compute_openssh_fingerprint(lt)
                    .map(|fp| fp == fingerprint)
                    .unwrap_or(false)
        });
        if !already_present {
            let mut next = existing;
            if !next.is_empty() && !next.ends_with('\n') {
                next.push('\n');
            }
            next.push_str(trimmed);
            next.push('\n');
            write_atomic_private(&self.authorized_keys_path, next.as_bytes())?;
        }

        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        Ok(AuthorizedKeyEntry {
            key_type: parts[0].to_string(),
            fingerprint,
            comment: parts.get(2).map(|s| (*s).to_string()),
            raw_line: trimmed.to_string(),
        })
    }

    /// Removes any key matching `fingerprint_or_key` from `authorized_keys`.
    pub fn remove_authorized_key(&self, fingerprint_or_key: &str) -> Result<bool> {
        let Some(existing) = self.read_authorized_keys_nofollow()? else {
            return Ok(false);
        };
        let target = fingerprint_or_key.trim();
        let mut kept = Vec::new();
        let mut removed = false;
        for line in existing.lines() {
            let trimmed = line.trim();
            let matches = trimmed == target
                || compute_openssh_fingerprint(trimmed)
                    .map(|fp| fp == target)
                    .unwrap_or(false);
            if matches {
                removed = true;
            } else {
                kept.push(line);
            }
        }
        if removed {
            let mut out = kept.join("\n");
            if !out.is_empty() {
                out.push('\n');
            }
            write_atomic_private(&self.authorized_keys_path, out.as_bytes())?;
        }
        Ok(removed)
    }
}
