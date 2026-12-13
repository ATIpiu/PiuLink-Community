//! Pure-Rust Windows OpenSSH server status probe & `authorized_keys` CRUD manager.

use crate::config::atomic_write;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_SSH_PORT: u16 = 22;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshServerStatus {
    pub installed: bool,
    pub running: bool,
    pub status: String,
    pub username: String,
    pub port: u16,
    pub authorized_keys_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshAuthorizedKey {
    pub key_type: String,
    pub key_data: String,
    pub comment: String,
    pub raw_line: String,
}

/// Manages `authorized_keys` file operations and OpenSSH server probing.
#[derive(Debug, Clone)]
pub struct SshManager {
    authorized_keys_path: PathBuf,
    sshd_config_path: PathBuf,
}

impl Default for SshManager {
    fn default() -> Self {
        Self {
            authorized_keys_path: default_authorized_keys_path(),
            sshd_config_path: default_sshd_config_path(),
        }
    }
}

impl SshManager {
    pub fn new(authorized_keys_path: PathBuf, sshd_config_path: PathBuf) -> Self {
        Self {
            authorized_keys_path,
            sshd_config_path,
        }
    }

    pub fn authorized_keys_path(&self) -> &Path {
        &self.authorized_keys_path
    }

    pub fn configured_port(&self) -> u16 {
        parse_sshd_config_port(&self.sshd_config_path).unwrap_or(DEFAULT_SSH_PORT)
    }

    pub fn probe_status(&self) -> SshServerStatus {
        let username = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "user".to_string());
        let port = self.configured_port();
        let installed = is_sshd_service_registered();
        let running = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_millis(120),
        )
        .is_ok();

        let status = if running {
            "Running".to_string()
        } else if installed {
            "Stopped".to_string()
        } else {
            "Not installed".to_string()
        };

        SshServerStatus {
            installed,
            running,
            status,
            username,
            port,
            authorized_keys_path: self.authorized_keys_path.to_string_lossy().to_string(),
        }
    }

    /// Reads and parses all valid OpenSSH public keys from `authorized_keys`.
    pub fn list_keys(&self) -> Result<Vec<SshAuthorizedKey>> {
        if !self.authorized_keys_path.is_file() {
            return Ok(Vec::new());
        }
        let content = fs::read_to_string(&self.authorized_keys_path)?;
        Ok(parse_authorized_keys(&content))
    }

    /// Adds a public key to `authorized_keys` (idempotent: replaces matching key line while
    /// preserving comments, blank lines, and unrelated key options).
    pub fn add_key(&self, public_key: &str) -> Result<SshAuthorizedKey> {
        let parsed = parse_single_key(public_key)?;
        let mut lines = self.read_raw_lines()?;
        let mut replaced = false;
        for line in &mut lines {
            if let Ok(existing) = parse_single_key(line) {
                if existing.key_type == parsed.key_type && existing.key_data == parsed.key_data {
                    *line = parsed.raw_line.clone();
                    replaced = true;
                    break;
                }
            }
        }
        if !replaced {
            lines.push(parsed.raw_line.clone());
        }
        self.write_raw_lines(&lines)?;
        Ok(parsed)
    }

    /// Removes a public key by exact key match only (exact `raw_line`, parsed `(key_type, key_data)`,
    /// or exact `key_data`). Preserves all comments, blank lines, and other keys/options.
    /// Returns `true` if at least one key was removed.
    pub fn remove_key(&self, selector: &str) -> Result<bool> {
        let needle = selector.trim();
        if needle.is_empty() {
            bail!("Key selector cannot be empty.");
        }
        let mut lines = self.read_raw_lines()?;
        let before = lines.len();
        let parsed_needle = parse_single_key(needle).ok();
        lines.retain(|line| {
            let Ok(k) = parse_single_key(line) else {
                // Preserve comments, blank lines, and unrecognized lines verbatim.
                return true;
            };
            if let Some(ref target) = parsed_needle {
                !(k.key_type == target.key_type && k.key_data == target.key_data)
            } else {
                k.key_data != needle && k.raw_line != needle
            }
        });
        let removed = lines.len() != before;
        if removed {
            self.write_raw_lines(&lines)?;
        }
        Ok(removed)
    }

    fn read_raw_lines(&self) -> Result<Vec<String>> {
        if !self.authorized_keys_path.is_file() {
            return Ok(Vec::new());
        }
        let content = fs::read_to_string(&self.authorized_keys_path)?;
        Ok(content.lines().map(ToOwned::to_owned).collect())
    }

    fn write_raw_lines(&self, lines: &[String]) -> Result<()> {
        if let Some(parent) = self.authorized_keys_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = String::new();
        for line in lines {
            out.push_str(line);
            out.push('\n');
        }
        atomic_write(&self.authorized_keys_path, out.as_bytes())
    }
}

pub fn default_authorized_keys_path() -> PathBuf {
    if let Ok(profile) = std::env::var("USERPROFILE") {
        if !profile.is_empty() {
            return PathBuf::from(profile).join(".ssh").join("authorized_keys");
        }
    }
    PathBuf::from(".ssh").join("authorized_keys")
}

pub fn default_sshd_config_path() -> PathBuf {
    if let Ok(program_data) = std::env::var("ProgramData") {
        if !program_data.is_empty() {
            return PathBuf::from(program_data).join("ssh").join("sshd_config");
        }
    }
    PathBuf::from(r"C:\ProgramData\ssh\sshd_config")
}

pub fn parse_sshd_config_port(path: &Path) -> Option<u16> {
    let content = fs::read_to_string(path).ok()?;
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let key = parts.next()?;
        if key.eq_ignore_ascii_case("Port") {
            if let Some(val) = parts.next() {
                if let Ok(port) = val.parse::<u16>() {
                    if port > 0 {
                        return Some(port);
                    }
                }
            }
        }
    }
    None
}

pub fn parse_authorized_keys(content: &str) -> Vec<SshAuthorizedKey> {
    content
        .lines()
        .filter_map(|line| parse_single_key(line).ok())
        .collect()
}

fn is_supported_ssh_key_type(token: &str) -> bool {
    matches!(
        token,
        "ssh-ed25519"
            | "ssh-rsa"
            | "ecdsa-sha2-nistp256"
            | "ecdsa-sha2-nistp384"
            | "ecdsa-sha2-nistp521"
            | "sk-ssh-ed25519@openssh.com"
            | "sk-ecdsa-sha2-nistp256@openssh.com"
    )
}

fn is_valid_base64_blob(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 16 || bytes.len() % 4 != 0 {
        return false;
    }
    let mut padding_seen = false;
    let mut pad_count = 0usize;
    for &b in bytes {
        if b == b'=' {
            padding_seen = true;
            pad_count += 1;
            if pad_count > 2 {
                return false;
            }
        } else if padding_seen {
            return false;
        } else if !(b.is_ascii_alphanumeric() || b == b'+' || b == b'/') {
            return false;
        }
    }
    true
}

/// Splits an optional leading OpenSSH options field (which may contain quoted spaces)
/// from the `key_type key_data [comment]` remainder.
fn split_options_and_key(trimmed: &str) -> (&str, &str) {
    let first_token = trimmed.split_whitespace().next().unwrap_or("");
    if is_supported_ssh_key_type(first_token) {
        return ("", trimmed);
    }
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in trimmed.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if !in_quotes && ch.is_whitespace() {
            let rest = trimmed[idx..].trim_start();
            let next_tok = rest.split_whitespace().next().unwrap_or("");
            if is_supported_ssh_key_type(next_tok) {
                return (trimmed[..idx].trim(), rest);
            }
        }
    }
    ("", trimmed)
}

pub fn parse_single_key(line: &str) -> Result<SshAuthorizedKey> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        bail!("Empty or comment line is not a valid SSH public key.");
    }
    if trimmed.chars().any(char::is_control) {
        bail!("SSH public key contains control characters.");
    }
    let (options, key_part) = split_options_and_key(trimmed);
    let mut parts = key_part.split_whitespace();
    let Some(key_type) = parts.next() else {
        bail!("Missing SSH key type.");
    };
    if !is_supported_ssh_key_type(key_type) {
        bail!("Unsupported SSH key type: {key_type}");
    }
    let Some(key_data) = parts.next() else {
        bail!("Missing SSH key material.");
    };
    if !is_valid_base64_blob(key_data) {
        bail!("Invalid base64 SSH key material.");
    }
    let comment = parts.collect::<Vec<_>>().join(" ");
    let mut raw_line = String::new();
    if !options.is_empty() {
        raw_line.push_str(options);
        raw_line.push(' ');
    }
    raw_line.push_str(key_type);
    raw_line.push(' ');
    raw_line.push_str(key_data);
    if !comment.is_empty() {
        raw_line.push(' ');
        raw_line.push_str(&comment);
    }
    Ok(SshAuthorizedKey {
        key_type: key_type.to_string(),
        key_data: key_data.to_string(),
        comment,
        raw_line,
    })
}

#[cfg(windows)]
fn is_sshd_service_registered() -> bool {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };

    let subkey: Vec<u16> = r"SYSTEM\CurrentControlSet\Services\sshd"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut key: HKEY = null_mut();
    let status = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut key) };
    if status == ERROR_SUCCESS {
        unsafe { RegCloseKey(key) };
        true
    } else {
        false
    }
}

#[cfg(not(windows))]
fn is_sshd_service_registered() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "piulink-ssh-{tag}-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ssh_authorized_keys_crud_and_sshd_config_port() {
        let dir = temp_dir("crud");
        let keys_path = dir.join("authorized_keys");
        let cfg_path = dir.join("sshd_config");
        fs::write(&cfg_path, "# comment\nPort 2222\n").unwrap();

        let key1 = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataOne12345678901== alice@tablet";
        let key2 = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQMockKeyDataTwo1234567890== bob@laptop";

        // Seed file with a comment and an options-prefixed key that must be preserved.
        fs::write(
            &keys_path,
            "# Admin keys\nno-port-forwarding,from=\"10.0.0.1\" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIPreservedOptKey1234567890== ops@bastion\n",
        )
        .unwrap();

        let mgr = SshManager::new(keys_path.clone(), cfg_path);
        assert_eq!(mgr.configured_port(), 2222);
        assert_eq!(mgr.list_keys().unwrap().len(), 1);

        let added1 = mgr.add_key(key1).unwrap();
        assert_eq!(added1.key_type, "ssh-ed25519");
        assert_eq!(added1.comment, "alice@tablet");

        // Adding same key with updated comment deduplicates.
        mgr.add_key("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataOne12345678901== alice@ipad")
            .unwrap();
        mgr.add_key(key2).unwrap();

        let listed = mgr.list_keys().unwrap();
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[1].comment, "alice@ipad");

        // Reject invalid key & invalid base64
        assert!(mgr.add_key("not-a-key 123").is_err());
        assert!(mgr.add_key("ssh-ed25519 not-valid-base64===").is_err());
        assert!(mgr.add_key("ssh-ed25519 AAAA=BBBBCCCCDDDD").is_err());

        // Removing by comment MUST NOT delete any key
        assert!(!mgr.remove_key("alice@ipad").unwrap());
        assert_eq!(mgr.list_keys().unwrap().len(), 3);

        // Remove by full key and by exact key_data
        assert!(mgr.remove_key(key2).unwrap());
        assert_eq!(mgr.list_keys().unwrap().len(), 2);
        assert!(mgr
            .remove_key("AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataOne12345678901==")
            .unwrap());
        assert_eq!(mgr.list_keys().unwrap().len(), 1);
        assert!(!mgr.remove_key("nonexistent").unwrap());

        // Comment and options-prefixed key remain intact on disk
        let final_content = fs::read_to_string(&keys_path).unwrap();
        assert!(final_content.contains("# Admin keys"));
        assert!(final_content.contains("no-port-forwarding,from=\"10.0.0.1\""));

        let _ = fs::remove_dir_all(&dir);
    }
}
