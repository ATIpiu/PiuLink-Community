//! Pure-Rust SSH profile store + remote command & SFTP helper for PiuLink Linux Client.

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::{STANDARD, STANDARD_NO_PAD}, Engine as _};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::process::Command;
use subtle::ConstantTimeEq;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshProfile {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub identity_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_key_fingerprint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHostKeyInfo {
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub fingerprint: String,
    pub known_hosts_line: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshStore {
    pub profiles: Vec<SshProfile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshExecResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl SshStore {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("read SSH profiles {}", path.display()))?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let raw = serde_json::to_string_pretty(self)?;
        piulink_client_app::write_file_atomic(path, raw.as_bytes())?;
        Ok(())
    }

    pub fn upsert(
        &mut self,
        id: Option<String>,
        name: String,
        host: String,
        port: u16,
        username: String,
        identity_file: Option<String>,
    ) -> Result<SshProfile> {
        let trimmed_host = host.trim();
        let trimmed_user = username.trim();
        if trimmed_host.is_empty() || trimmed_user.is_empty() {
            bail!("SSH host and username are required");
        }
        if trimmed_host.starts_with('-')
            || trimmed_host.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            bail!("Invalid SSH host");
        }
        if trimmed_user.starts_with('-')
            || trimmed_user.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            bail!("Invalid SSH username");
        }
        let cleaned_identity = identity_file.and_then(|s| {
            let t = s.trim();
            if t.is_empty() { None } else { Some(t.to_string()) }
        });
        if let Some(ref key_path) = cleaned_identity {
            if key_path.starts_with('-') || key_path.chars().any(char::is_control) {
                bail!("Invalid SSH identity file path");
            }
        }
        let existing_fp = id
            .as_deref()
            .and_then(|eid| self.profiles.iter().find(|p| p.id == eid))
            .and_then(|p| {
                if p.host.eq_ignore_ascii_case(trimmed_host) && p.port == if port == 0 { 22 } else { port } {
                    p.host_key_fingerprint.clone()
                } else {
                    None
                }
            });
        let profile = SshProfile {
            id: id.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| Uuid::new_v4().to_string()),
            name: if name.trim().is_empty() {
                format!("{trimmed_user}@{trimmed_host}")
            } else {
                name
            },
            host: trimmed_host.to_string(),
            port: if port == 0 { 22 } else { port },
            username: trimmed_user.to_string(),
            identity_file: cleaned_identity,
            host_key_fingerprint: existing_fp,
        };
        if let Some(slot) = self.profiles.iter_mut().find(|p| p.id == profile.id) {
            *slot = profile.clone();
        } else {
            self.profiles.push(profile.clone());
        }
        Ok(profile)
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.profiles.len();
        self.profiles.retain(|p| p.id != id);
        self.profiles.len() != before
    }

    pub fn get(&self, id: &str) -> Option<&SshProfile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut SshProfile> {
        self.profiles.iter_mut().find(|p| p.id == id)
    }
}

/// Computes OpenSSH `SHA256:<base64-no-pad>` fingerprint from a base64 public key blob.
pub fn compute_openssh_sha256_fingerprint(key_b64: &str) -> Result<String> {
    let raw = STANDARD
        .decode(key_b64.trim())
        .context("decode OpenSSH public key base64")?;
    let digest = Sha256::digest(&raw);
    Ok(format!("SHA256:{}", STANDARD_NO_PAD.encode(digest)))
}

fn known_hosts_host_token(host: &str, port: u16) -> String {
    if port == 22 {
        host.trim().to_string()
    } else {
        format!("[{}]:{port}", host.trim())
    }
}

/// Probes the remote SSH server's host public key via `ssh-keyscan` and returns its
/// `SHA256:...` fingerprint for explicit user verification before trusting.
pub fn probe_ssh_host_key(host: &str, port: u16) -> Result<SshHostKeyInfo> {
    let trimmed_host = host.trim();
    if trimmed_host.is_empty()
        || trimmed_host.starts_with('-')
        || trimmed_host.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        bail!("Invalid SSH host");
    }
    let port = if port == 0 { 22 } else { port };
    let out = Command::new("ssh-keyscan")
        .args(["-p", &port.to_string(), "-T", "5", trimmed_host])
        .output()
        .context("execute ssh-keyscan to inspect host public key")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!("ssh-keyscan failed for {trimmed_host}:{port}: {stderr}");
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut best: Option<SshHostKeyInfo> = None;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }
        let key_type = parts[1];
        let key_b64 = parts[2];
        let Ok(fp) = compute_openssh_sha256_fingerprint(key_b64) else {
            continue;
        };
        let entry = SshHostKeyInfo {
            host: trimmed_host.to_string(),
            port,
            key_type: key_type.to_string(),
            fingerprint: fp,
            known_hosts_line: format!(
                "{} {} {}",
                known_hosts_host_token(trimmed_host, port),
                key_type,
                key_b64
            ),
        };
        if key_type == "ssh-ed25519" {
            return Ok(entry);
        }
        if best.is_none() {
            best = Some(entry);
        }
    }
    best.ok_or_else(|| anyhow::anyhow!("no SSH host key returned by {trimmed_host}:{port}"))
}

/// Pins a user-confirmed SSH host key into `known_hosts_path` after constant-time
/// SHA-256 fingerprint verification.
pub fn confirm_and_pin_host_key(
    profile: &mut SshProfile,
    known_hosts_path: &Path,
    confirmed_fingerprint: &str,
) -> Result<SshHostKeyInfo> {
    let probed = probe_ssh_host_key(&profile.host, profile.port)?;
    let expected = confirmed_fingerprint.trim();
    if expected.is_empty()
        || expected.len() != probed.fingerprint.len()
        || !bool::from(expected.as_bytes().ct_eq(probed.fingerprint.as_bytes()))
    {
        bail!(
            "SSH host key fingerprint mismatch (expected {expected}, got {})",
            probed.fingerprint
        );
    }
    if let Some(parent) = known_hosts_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let token = known_hosts_host_token(&profile.host, profile.port);
    let existing = fs::read_to_string(known_hosts_path).unwrap_or_default();
    let mut lines: Vec<String> = existing
        .lines()
        .filter(|l| {
            let first = l.split_whitespace().next().unwrap_or("");
            first != token
        })
        .map(str::to_string)
        .collect();
    lines.push(probed.known_hosts_line.clone());
    let body = format!("{}\n", lines.join("\n"));
    crate::gamestream::write_private_file(known_hosts_path, body.as_bytes(), 0o600)?;
    profile.host_key_fingerprint = Some(probed.fingerprint.clone());
    Ok(probed)
}

fn has_pinned_known_host(known_hosts_path: &Path, host: &str, port: u16, expected_fp: Option<&str>) -> bool {
    let Ok(raw) = fs::read_to_string(known_hosts_path) else {
        return false;
    };
    let token = known_hosts_host_token(host, port);
    for line in raw.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 3 || parts[0] != token {
            continue;
        }
        if let Some(exp) = expected_fp {
            if let Ok(fp) = compute_openssh_sha256_fingerprint(parts[2]) {
                if exp.len() == fp.len() && bool::from(exp.as_bytes().ct_eq(fp.as_bytes())) {
                    return true;
                }
            }
        } else {
            return true;
        }
    }
    false
}

fn build_ssh_args(
    profile: &SshProfile,
    known_hosts_override: Option<&Path>,
) -> Result<Vec<String>> {
    if profile.username.starts_with('-')
        || profile.host.starts_with('-')
        || profile.username.chars().any(|c| c.is_whitespace() || c.is_control())
        || profile.host.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        bail!("Invalid SSH target in profile");
    }
    let mut args = vec![
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-o".to_string(),
        "ConnectTimeout=8".to_string(),
        "-o".to_string(),
        "StrictHostKeyChecking=yes".to_string(),
        "-p".to_string(),
        profile.port.to_string(),
    ];
    if let Some(kh) = known_hosts_override {
        args.push("-o".to_string());
        args.push(format!("UserKnownHostsFile={}", kh.display()));
    }
    if let Some(key) = &profile.identity_file {
        if key.starts_with('-') || key.chars().any(char::is_control) {
            bail!("Invalid SSH identity file path in profile");
        }
        args.push("-i".to_string());
        args.push(key.clone());
    }
    args.push("--".to_string());
    args.push(format!("{}@{}", profile.username, profile.host));
    Ok(args)
}

/// Runs a non-interactive SSH command against `profile` with strict host-key verification
/// (`StrictHostKeyChecking=yes`) using a pinned `known_hosts` file.
pub fn run_ssh_command_pinned(
    profile: &SshProfile,
    command: &str,
    known_hosts_path: &Path,
) -> Result<SshExecResult> {
    if !has_pinned_known_host(
        known_hosts_path,
        &profile.host,
        profile.port,
        profile.host_key_fingerprint.as_deref(),
    ) {
        bail!(
            "SSH host key for {}:{} is not pinned/confirmed; verify the SHA-256 host key fingerprint before connecting",
            profile.host,
            profile.port
        );
    }
    let args = build_ssh_args(profile, Some(known_hosts_path))?;
    let mut cmd = Command::new("ssh");
    cmd.args(&args);
    cmd.arg(command);

    let out = cmd.output().context("execute ssh command")?;
    Ok(SshExecResult {
        exit_code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
    })
}

/// Runs a non-interactive SSH command against `profile` using the system OpenSSH client
/// with `StrictHostKeyChecking=yes` (never auto-accepting unknown host keys).
pub fn run_ssh_command(profile: &SshProfile, command: &str) -> Result<SshExecResult> {
    let args = build_ssh_args(profile, None)?;
    let mut cmd = Command::new("ssh");
    cmd.args(&args);
    cmd.arg(command);

    let out = cmd.output().context("execute ssh command")?;
    Ok(SshExecResult {
        exit_code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
    })
}

/// Lists a remote directory over SFTP/SSH (`ls -la -- <remote_dir>`).
pub fn list_remote_dir(profile: &SshProfile, remote_dir: &str) -> Result<SshExecResult> {
    let safe_dir = remote_dir.replace('\'', "'\\''");
    run_ssh_command(profile, &format!("ls -la -- '{safe_dir}'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_args_enforce_strict_host_key_checking_yes_never_accept_new() {
        let prof = SshProfile {
            id: "id-1".to_string(),
            name: "box".to_string(),
            host: "192.168.1.10".to_string(),
            port: 2222,
            username: "alice".to_string(),
            identity_file: None,
            host_key_fingerprint: None,
        };
        let args = build_ssh_args(&prof, None).unwrap();
        assert!(args.contains(&"StrictHostKeyChecking=yes".to_string()));
        assert!(!args.iter().any(|a| a.contains("accept-new")));
    }

    #[test]
    fn pinned_known_hosts_requires_matching_fingerprint() {
        let dir = std::env::temp_dir().join(format!("piulink-ssh-kh-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        let kh = dir.join("ssh_known_hosts");
        let raw_key = b"ssh-ed25519-test-blob";
        let b64 = STANDARD.encode(raw_key);
        let fp = compute_openssh_sha256_fingerprint(&b64).unwrap();
        fs::write(&kh, format!("[10.0.0.2]:2222 ssh-ed25519 {b64}\n")).unwrap();

        assert!(has_pinned_known_host(&kh, "10.0.0.2", 2222, Some(&fp)));
        assert!(!has_pinned_known_host(&kh, "10.0.0.2", 2222, Some("SHA256:wrong")));
        assert!(!has_pinned_known_host(&kh, "10.0.0.3", 2222, Some(&fp)));

        let _ = fs::remove_dir_all(&dir);
    }
}
