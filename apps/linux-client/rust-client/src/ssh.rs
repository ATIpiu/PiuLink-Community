//! Pure-Rust SSH profile store + remote command & SFTP helper for PiuLink Linux Client.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::process::Command;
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
        fs::write(path, raw)?;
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
}

/// Runs a non-interactive SSH command against `profile` using the system OpenSSH client.
pub fn run_ssh_command(profile: &SshProfile, command: &str) -> Result<SshExecResult> {
    if profile.username.starts_with('-')
        || profile.host.starts_with('-')
        || profile.username.chars().any(|c| c.is_whitespace() || c.is_control())
        || profile.host.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        bail!("Invalid SSH target in profile");
    }
    let mut cmd = Command::new("ssh");
    cmd.args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=8",
        "-o",
        "StrictHostKeyChecking=accept-new",
        "-p",
        &profile.port.to_string(),
    ]);
    if let Some(key) = &profile.identity_file {
        if key.starts_with('-') || key.chars().any(char::is_control) {
            bail!("Invalid SSH identity file path in profile");
        }
        cmd.args(["-i", key]);
    }
    cmd.arg("--");
    cmd.arg(format!("{}@{}", profile.username, profile.host));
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
