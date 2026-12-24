//! Pure-Rust persistent storage for Android computers, preferences, remarks,
//! and connection history.
//!
//! Sensitive auto-unlock credentials are never stored in Rust plaintext JSON; they
//! remain exclusively in Java `UnlockCredentialStore` (AndroidKeyStore AES-256-GCM).

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostState {
    Unknown,
    Online,
    Offline,
}

impl Default for HostState {
    fn default() -> Self {
        Self::Unknown
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostPairState {
    NotPaired,
    Paired,
}

impl Default for HostPairState {
    fn default() -> Self {
        Self::NotPaired
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AndroidComputer {
    pub uuid: String,
    pub name: String,
    #[serde(default)]
    pub remark: String,
    #[serde(default)]
    pub local_address: Option<String>,
    #[serde(default)]
    pub remote_address: Option<String>,
    #[serde(default)]
    pub manual_address: Option<String>,
    #[serde(default)]
    pub ipv6_address: Option<String>,
    #[serde(default)]
    pub active_address: Option<String>,
    #[serde(default = "default_http_port")]
    pub http_port: u16,
    #[serde(default = "default_https_port")]
    pub https_port: u16,
    #[serde(default = "default_companion_port")]
    pub companion_port: u16,
    #[serde(default)]
    pub mac_address: Option<String>,
    #[serde(default)]
    pub server_cert_der_b64: Option<String>,
    #[serde(default)]
    pub pair_state: HostPairState,
    #[serde(default)]
    pub state: HostState,
    #[serde(default)]
    pub running_game_id: u32,
    #[serde(default)]
    pub invite_url: Option<String>,
    #[serde(default)]
    pub invite_only: bool,
    #[serde(default)]
    pub last_connected_ms: u64,
    #[serde(default)]
    pub server_codec_modes: u32,
    #[serde(default)]
    pub app_version: Option<String>,
}

fn default_http_port() -> u16 {
    47989
}
fn default_https_port() -> u16 {
    47984
}
fn default_companion_port() -> u16 {
    48011
}

impl AndroidComputer {
    pub fn preferred_address(&self) -> Option<&str> {
        self.active_address
            .as_deref()
            .or(self.local_address.as_deref())
            .or(self.manual_address.as_deref())
            .or(self.remote_address.as_deref())
            .or(self.ipv6_address.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn display_name(&self) -> &str {
        if !self.remark.trim().is_empty() {
            self.remark.trim()
        } else if !self.name.trim().is_empty() {
            self.name.trim()
        } else {
            self.preferred_address().unwrap_or(&self.uuid)
        }
    }

    pub fn server_cert_der(&self) -> Option<Vec<u8>> {
        let b64 = self.server_cert_der_b64.as_deref()?;
        base64::engine::general_purpose::STANDARD.decode(b64).ok()
    }

    pub fn to_matte_json(&self, has_auto_unlock: bool) -> serde_json::Value {
        serde_json::json!({
            "uuid": self.uuid,
            "name": self.name,
            "remark": self.remark,
            "displayName": self.display_name(),
            "address": self.preferred_address().unwrap_or(""),
            "localAddress": self.local_address.as_deref().unwrap_or(""),
            "remoteAddress": self.remote_address.as_deref().unwrap_or(""),
            "manualAddress": self.manual_address.as_deref().unwrap_or(""),
            "httpPort": self.http_port,
            "httpsPort": self.https_port,
            "companionPort": self.companion_port,
            "macAddress": self.mac_address.as_deref().unwrap_or(""),
            "paired": self.pair_state == HostPairState::Paired,
            "online": self.state == HostState::Online,
            "state": match self.state {
                HostState::Online => "ONLINE",
                HostState::Offline => "OFFLINE",
                HostState::Unknown => "UNKNOWN",
            },
            "runningGameId": self.running_game_id,
            "inviteOnly": self.invite_only,
            "hasInvite": self.invite_url.as_deref().map(|s| !s.is_empty()).unwrap_or(false),
            "lastConnectedMs": self.last_connected_ms,
            "hasAutoUnlock": has_auto_unlock,
            "hasServerCert": self.server_cert_der_b64.is_some(),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub uuid: String,
    pub name: String,
    pub address: String,
    pub route: String,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PersistedState {
    pub computers: Vec<AndroidComputer>,
    pub prefs: BTreeMap<String, String>,
    pub history: Vec<HistoryEntry>,
}

pub struct AndroidStorage {
    state_path: PathBuf,
    pub state: PersistedState,
}

impl AndroidStorage {
    pub fn load(data_dir: &Path) -> Self {
        let state_dir = data_dir.join("rust_state");
        let _ = fs::create_dir_all(&state_dir);
        let state_path = state_dir.join("android_state.json");
        let raw_text = fs::read_to_string(&state_path).ok();
        let had_legacy_secrets = raw_text
            .as_deref()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
            .and_then(|v| v.as_object().map(|o| o.contains_key("unlockCredentials")))
            .unwrap_or(false);
        let mut state: PersistedState = raw_text
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        apply_default_prefs(&mut state.prefs);
        let storage = Self { state_path, state };
        if had_legacy_secrets {
            // Scrub any legacy plaintext unlockCredentials left by older versions.
            let _ = storage.save();
        }
        storage
    }

    pub fn save(&self) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(&self.state)?;
        let tmp = self.state_path.with_extension("json.tmp");
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp)
            .with_context(|| format!("open {}", tmp.display()))?;
        file.write_all(&bytes)
            .with_context(|| format!("write {}", tmp.display()))?;
        file.sync_all()
            .with_context(|| format!("sync {}", tmp.display()))?;
        drop(file);
        fs::rename(&tmp, &self.state_path)
            .with_context(|| format!("rename to {}", self.state_path.display()))?;
        Ok(())
    }

    pub fn upsert_computer(&mut self, mut pc: AndroidComputer) -> Result<()> {
        if let Some(existing) = self
            .state
            .computers
            .iter_mut()
            .find(|c| c.uuid.eq_ignore_ascii_case(&pc.uuid))
        {
            if pc.remark.is_empty() {
                pc.remark = existing.remark.clone();
            }
            if pc.server_cert_der_b64.is_none() {
                pc.server_cert_der_b64 = existing.server_cert_der_b64.clone();
            }
            if pc.mac_address.is_none() {
                pc.mac_address = existing.mac_address.clone();
            }
            if pc.invite_url.is_none() {
                pc.invite_url = existing.invite_url.clone();
            }
            if pc.last_connected_ms == 0 {
                pc.last_connected_ms = existing.last_connected_ms;
            }
            if pc.local_address.is_none() {
                pc.local_address = existing.local_address.clone();
            }
            if pc.remote_address.is_none() {
                pc.remote_address = existing.remote_address.clone();
            }
            if pc.manual_address.is_none() {
                pc.manual_address = existing.manual_address.clone();
            }
            if pc.pair_state == HostPairState::NotPaired
                && existing.pair_state == HostPairState::Paired
                && pc.state != HostState::Online
            {
                pc.pair_state = HostPairState::Paired;
            }
            *existing = pc;
        } else {
            self.state.computers.push(pc);
        }
        self.save()
    }

    pub fn remove_computer(&mut self, uuid: &str) -> Result<bool> {
        let before = self.state.computers.len();
        self.state
            .computers
            .retain(|c| !c.uuid.eq_ignore_ascii_case(uuid));
        let removed = self.state.computers.len() != before;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    pub fn find_computer(&self, uuid: &str) -> Option<&AndroidComputer> {
        self.state
            .computers
            .iter()
            .find(|c| c.uuid.eq_ignore_ascii_case(uuid))
    }

    pub fn find_computer_mut(&mut self, uuid: &str) -> Option<&mut AndroidComputer> {
        self.state
            .computers
            .iter_mut()
            .find(|c| c.uuid.eq_ignore_ascii_case(uuid))
    }

    pub fn set_remark(&mut self, uuid: &str, remark: &str) -> Result<()> {
        if let Some(pc) = self.find_computer_mut(uuid) {
            pc.remark = remark.trim().to_string();
            self.save()?;
        }
        Ok(())
    }

    pub fn set_pref(&mut self, key: &str, val: &str) -> Result<()> {
        self.state.prefs.insert(key.to_string(), val.to_string());
        self.save()
    }

    pub fn get_pref(&self, key: &str) -> Option<&str> {
        self.state.prefs.get(key).map(String::as_str)
    }

    pub fn save_auto_unlock(&mut self, _uuid: &str, _credential: &str) -> Result<()> {
        bail!("plaintext auto-unlock storage disabled; delegate to AndroidKeyStore UnlockCredentialStore")
    }

    pub fn clear_auto_unlock(&mut self, _uuid: &str) -> Result<()> {
        Ok(())
    }

    pub fn has_auto_unlock(&self, _uuid: &str) -> bool {
        false
    }

    pub fn push_history(&mut self, entry: HistoryEntry) -> Result<()> {
        self.state.history.retain(|h| {
            !(h.uuid.eq_ignore_ascii_case(&entry.uuid) && h.address == entry.address)
        });
        self.state.history.insert(0, entry);
        self.state.history.truncate(30);
        self.save()
    }

    pub fn computers_matte_json(&self) -> Vec<serde_json::Value> {
        let mut sorted = self.state.computers.clone();
        sorted.sort_by(|a, b| {
            b.last_connected_ms
                .cmp(&a.last_connected_ms)
                .then_with(|| (b.state == HostState::Online).cmp(&(a.state == HostState::Online)))
                .then_with(|| {
                    (b.pair_state == HostPairState::Paired)
                        .cmp(&(a.pair_state == HostPairState::Paired))
                })
                .then_with(|| a.display_name().cmp(b.display_name()))
        });
        sorted
            .iter()
            .map(|pc| pc.to_matte_json(self.has_auto_unlock(&pc.uuid)))
            .collect()
    }
}

fn apply_default_prefs(prefs: &mut BTreeMap<String, String>) {
    let defaults = [
        ("list_resolution", "1920x1080"),
        ("list_fps", "60"),
        ("seekbar_bitrate_kbps", "20000"),
        ("list_video_format", "auto"),
        ("list_audio_config", "2"),
        ("checkbox_enable_hdr", "false"),
        ("checkbox_enable_pip", "true"),
        ("checkbox_enable_perf_overlay", "false"),
        ("checkbox_touchscreen_trackpad", "true"),
        ("list_trackpad_speed", "1.0"),
        ("checkbox_absolute_mouse_mode", "false"),
        ("checkbox_enable_audiofx", "false"),
        ("checkbox_enable_sops", "true"),
        ("checkbox_play_host_audio", "false"),
        ("checkbox_disable_warnings", "false"),
        ("checkbox_vibrate_osc", "true"),
        ("checkbox_vibrate_fallback", "false"),
        ("checkbox_enable_gamepad_motion", "true"),
        ("checkbox_usb_driver", "true"),
        ("checkbox_enable_ds5_usbip", "false"),
        ("checkbox_enable_mic_usbip", "false"),
        ("checkbox_auto_bitrate", "true"),
        ("checkbox_aaudio_enabled", "true"),
        ("checkbox_ndk_mediacodec_enabled", "true"),
        ("matte_transparent", "false"),
        ("matte_reduced_motion", "false"),
        ("list_frame_pacing", "balanced"),
        ("list_language", "default"),
    ];
    for (k, v) in defaults {
        prefs.entry(k.to_string()).or_insert_with(|| v.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_never_persists_plaintext_unlock_credentials_and_scrubs_legacy() {
        let dir = std::env::temp_dir().join(format!("piulink_storage_test_{}", uuid::Uuid::new_v4()));
        let state_dir = dir.join("rust_state");
        fs::create_dir_all(&state_dir).unwrap();
        let state_path = state_dir.join("android_state.json");
        fs::write(
            &state_path,
            r#"{"computers":[],"prefs":{},"unlockCredentials":{"pc1":"super-secret-password"},"history":[]}"#,
        )
        .unwrap();

        let mut storage = AndroidStorage::load(&dir);
        assert!(storage.save_auto_unlock("pc1", "secret2").is_err());
        assert!(!storage.has_auto_unlock("pc1"));
        let on_disk = fs::read_to_string(&state_path).unwrap();
        assert!(!on_disk.contains("unlockCredentials"));
        assert!(!on_disk.contains("super-secret-password"));
        assert!(!on_disk.contains("secret2"));

        let _ = fs::remove_dir_all(&dir);
    }
}
