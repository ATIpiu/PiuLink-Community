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
        if host.trim().is_empty() || username.trim().is_empty() {
            bail!("SSH host and username are required");
        }
        let profile = SshProfile {
            id: id.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| Uuid::new_v4().to_string()),
            name: if name.trim().is_empty() {
                format!("{username}@{host}")
            } else {
                name
            },
            host: host.trim().to_string(),
            port: if port == 0 { 22 } else { port },
            username: username.trim().to_string(),
            identity_file: identity_file.filter(|s| !s.trim().is_empty()),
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
        cmd.args(["-i", key]);
    }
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
