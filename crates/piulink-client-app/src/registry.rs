use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ComputerState {
    #[default]
    Unknown,
    Online,
    Offline,
    Pairing,
    Streaming,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PairState {
    #[default]
    NotPaired,
    Paired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerRecord {
    pub uuid: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remark: Option<String>,
    pub local_address: Option<String>,
    pub remote_address: Option<String>,
    pub manual_address: Option<String>,
    pub ipv6_address: Option<String>,
    pub mac_address: Option<String>,
    #[serde(default = "default_http_port")]
    pub http_port: u16,
    #[serde(default = "default_https_port")]
    pub https_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub companion_port: Option<u16>,
    #[serde(default)]
    pub state: ComputerState,
    #[serde(default)]
    pub pair_state: PairState,
    #[serde(default)]
    pub server_cert_pem: Option<String>,
    #[serde(default)]
    pub last_seen_epoch_ms: u64,
    /// Per-host stream settings override (isolates hosts from global `stream-prefs.json`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_prefs: Option<crate::StreamPrefs>,
    /// Per-host Super Screen preference override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smart_super_screen: Option<bool>,
    /// Per-host privacy screen (host display off) override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_screen: Option<bool>,
    /// Per-host lock-on-disconnect override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_on_disconnect: Option<bool>,
    /// Per-host capture-system-keys override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_system_keys: Option<bool>,
}

fn default_http_port() -> u16 {
    48989
}

fn default_https_port() -> u16 {
    48984
}

impl ComputerRecord {
    pub fn new(uuid: impl Into<String>, name: impl Into<String>, address: impl Into<String>) -> Self {
        Self {
            uuid: uuid.into(),
            name: name.into(),
            remark: None,
            local_address: Some(address.into()),
            remote_address: None,
            manual_address: None,
            ipv6_address: None,
            mac_address: None,
            http_port: 48989,
            https_port: 48984,
            companion_port: None,
            state: ComputerState::Unknown,
            pair_state: PairState::NotPaired,
            server_cert_pem: None,
            last_seen_epoch_ms: 0,
            stream_prefs: None,
            smart_super_screen: None,
            privacy_screen: None,
            lock_on_disconnect: None,
            capture_system_keys: None,
        }
    }

    /// Returns this host's effective `StreamPrefs`, falling back to `defaults` if no
    /// per-host override is stored.
    pub fn effective_stream_prefs(&self, defaults: &crate::StreamPrefs) -> crate::StreamPrefs {
        self.stream_prefs.clone().unwrap_or_else(|| defaults.clone())
    }

    /// Returns the preferred reachable address in priority order:
    /// manual -> local -> remote -> ipv6.
    pub fn preferred_address(&self) -> Option<&str> {
        self.manual_address
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.local_address.as_deref().filter(|s| !s.trim().is_empty()))
            .or_else(|| self.remote_address.as_deref().filter(|s| !s.trim().is_empty()))
            .or_else(|| self.ipv6_address.as_deref().filter(|s| !s.trim().is_empty()))
    }

    pub fn matches_address(&self, addr: &str) -> bool {
        let needle = addr.trim();
        if needle.is_empty() {
            return false;
        }
        [
            self.local_address.as_deref(),
            self.remote_address.as_deref(),
            self.manual_address.as_deref(),
            self.ipv6_address.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|candidate| candidate.trim().eq_ignore_ascii_case(needle))
    }

    /// Enforces valid state machine transitions for a computer entry.
    pub fn transition_to(&mut self, next: ComputerState) -> Result<()> {
        let allowed = match (self.state, next) {
            (a, b) if a == b => true,
            (ComputerState::Unknown, ComputerState::Online | ComputerState::Offline) => true,
            (
                ComputerState::Offline,
                ComputerState::Online | ComputerState::Unknown,
            ) => true,
            (
                ComputerState::Online,
                ComputerState::Offline | ComputerState::Pairing | ComputerState::Streaming,
            ) => true,
            (
                ComputerState::Pairing,
                ComputerState::Online | ComputerState::Offline,
            ) => true,
            (
                ComputerState::Streaming,
                ComputerState::Online | ComputerState::Offline,
            ) => true,
            _ => false,
        };
        if !allowed {
            bail!(
                "invalid computer state transition from {:?} to {:?}",
                self.state,
                next
            );
        }
        self.state = next;
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerRegistry {
    #[serde(default)]
    computers: Vec<ComputerRecord>,
}

impl ComputerRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn list(&self) -> &[ComputerRecord] {
        &self.computers
    }

    pub fn len(&self) -> usize {
        self.computers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.computers.is_empty()
    }

    pub fn get_by_uuid(&self, uuid: &str) -> Option<&ComputerRecord> {
        self.computers
            .iter()
            .find(|c| c.uuid.eq_ignore_ascii_case(uuid.trim()))
    }

    pub fn get_by_uuid_mut(&mut self, uuid: &str) -> Option<&mut ComputerRecord> {
        self.computers
            .iter_mut()
            .find(|c| c.uuid.eq_ignore_ascii_case(uuid.trim()))
    }

    pub fn get_by_address(&self, address: &str) -> Option<&ComputerRecord> {
        self.computers.iter().find(|c| c.matches_address(address))
    }

    /// Inserts a new computer record or updates an existing record with the same UUID.
    pub fn upsert(&mut self, record: ComputerRecord) -> Result<()> {
        if record.uuid.trim().is_empty() {
            bail!("computer uuid must not be empty");
        }
        if record.name.trim().is_empty() {
            bail!("computer name must not be empty");
        }
        // Store the trimmed uuid: lookups compare against `uuid.trim()`, so an
        // untrimmed stored uuid would never match and upsert would push a duplicate.
        let record = ComputerRecord {
            uuid: record.uuid.trim().to_string(),
            ..record
        };
        if let Some(existing) = self.get_by_uuid_mut(&record.uuid) {
            let preserved_remark = existing.remark.take();
            let preserved_companion_port = existing.companion_port.take();
            let preserved_stream_prefs = existing.stream_prefs.take();
            let preserved_smart_super_screen = existing.smart_super_screen.take();
            let preserved_privacy_screen = existing.privacy_screen.take();
            let preserved_lock_on_disconnect = existing.lock_on_disconnect.take();
            let preserved_capture_system_keys = existing.capture_system_keys.take();
            let mut next = record;
            if next.remark.is_none() {
                next.remark = preserved_remark;
            }
            if next.companion_port.is_none() {
                next.companion_port = preserved_companion_port;
            }
            if next.stream_prefs.is_none() {
                next.stream_prefs = preserved_stream_prefs;
            }
            if next.smart_super_screen.is_none() {
                next.smart_super_screen = preserved_smart_super_screen;
            }
            if next.privacy_screen.is_none() {
                next.privacy_screen = preserved_privacy_screen;
            }
            if next.lock_on_disconnect.is_none() {
                next.lock_on_disconnect = preserved_lock_on_disconnect;
            }
            if next.capture_system_keys.is_none() {
                next.capture_system_keys = preserved_capture_system_keys;
            }
            *existing = next;
        } else {
            self.computers.push(record);
        }
        Ok(())
    }

    /// Removes a computer by UUID, returning the removed record if found.
    pub fn remove(&mut self, uuid: &str) -> Option<ComputerRecord> {
        let idx = self
            .computers
            .iter()
            .position(|c| c.uuid.eq_ignore_ascii_case(uuid.trim()))?;
        Some(self.computers.remove(idx))
    }

    pub fn transition_state(&mut self, uuid: &str, next: ComputerState) -> Result<()> {
        let Some(comp) = self.get_by_uuid_mut(uuid) else {
            bail!("computer not found: {uuid}");
        };
        comp.transition_to(next)
    }

    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string_pretty(self).context("serialize computer registry")
    }

    pub fn from_json(raw: &str) -> Result<Self> {
        serde_json::from_str(raw).context("deserialize computer registry")
    }

    pub fn save_to_file(&self, path: &Path) -> Result<()> {
        let json = self.to_json()?;
        crate::write_file_atomic(path, json.as_bytes())
            .with_context(|| format!("write registry to {}", path.display()))
    }

    pub fn load_from_file(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::new());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("read registry from {}", path.display()))?;
        Self::from_json(&raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ports_match_piulink_48989_and_48984() {
        let created = ComputerRecord::new("u1", "Host", "192.168.1.10");
        assert_eq!(created.http_port, 48989);
        assert_eq!(created.https_port, 48984);

        let parsed: ComputerRecord = serde_json::from_str(
            r#"{"uuid":"u2","name":"Host2","localAddress":"192.168.1.11"}"#,
        )
        .unwrap();
        assert_eq!(parsed.http_port, 48989);
        assert_eq!(parsed.https_port, 48984);
    }
}
