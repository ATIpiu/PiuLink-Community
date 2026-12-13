//! Pure-Rust Direct Invite Host & Pre-login Invite Bridge.
//!
//! Replaces C# `DirectInviteHost.cs` and `PreloginInviteBridge.cs` for
//! managing P2P rendezvous invite state and pre-login handoff persistence.

use crate::config::atomic_write;
use crate::shared_text::local_data_dir;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreloginInviteState {
    pub enabled: bool,
    pub host_id: String,
    pub host_fingerprint: String,
    pub invite_link: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct PreloginInviteBridge {
    path: PathBuf,
}

impl Default for PreloginInviteBridge {
    fn default() -> Self {
        Self::new(
            local_data_dir()
                .join("PiuLink")
                .join("RustHost")
                .join("prelogin-invite.json"),
        )
    }
}

impl PreloginInviteBridge {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn publish(
        &self,
        host_id: &str,
        host_fingerprint: &str,
        invite_link: Option<&str>,
    ) -> Result<PreloginInviteState> {
        if host_id.trim().is_empty() || host_fingerprint.trim().is_empty() {
            bail!("Host ID and fingerprint cannot be empty.");
        }
        let state = PreloginInviteState {
            enabled: invite_link.is_some(),
            host_id: host_id.trim().to_string(),
            host_fingerprint: host_fingerprint.trim().to_string(),
            invite_link: invite_link.map(|s| s.trim().to_string()),
            updated_at: OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .unwrap_or_else(|_| "2026-01-01T00:00:00Z".to_string()),
        };
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        atomic_write(&self.path, &serde_json::to_vec_pretty(&state)?)?;
        Ok(state)
    }

    pub fn load(&self) -> Option<PreloginInviteState> {
        let bytes = fs::read(&self.path).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn clear(&self) -> Result<()> {
        if self.path.exists() {
            fs::remove_file(&self.path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn prelogin_invite_bridge_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-invite-bridge-{}",
            Uuid::new_v4().simple()
        ));
        let bridge = PreloginInviteBridge::new(dir.join("prelogin-invite.json"));
        let fp = "AB".repeat(32);
        let state = bridge
            .publish("host-1", &fp, Some("piulink://join?host=host-1"))
            .unwrap();
        assert!(state.enabled);
        assert_eq!(bridge.load().unwrap(), state);
        bridge.clear().unwrap();
        assert!(bridge.load().is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
