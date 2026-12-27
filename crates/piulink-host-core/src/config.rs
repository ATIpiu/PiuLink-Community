//! Host configuration, port derivation (`RustHostPortConfig`), and persistent host preferences.

use crate::shared_text::local_data_dir;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_HTTP_PORT: u16 = 48989;
pub const LEGACY_HTTP_PORT: u16 = 47989;
pub const MIN_PORT: u16 = 1024;
pub const MAX_PORT: u16 = 65514;
pub const COMPANION_PORT: u16 = 48011;
pub const FILE_TRANSFER_PORT: u16 = 48012;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostPreferences {
    #[serde(default = "default_true")]
    pub auto_start: bool,
    #[serde(default = "default_true")]
    pub silent_start: bool,
    #[serde(default = "default_true")]
    pub recover_windows: bool,
    #[serde(default = "default_true")]
    pub session_guardian: bool,
    #[serde(default, alias = "autoUnlockAgent")]
    pub auto_unlock_enabled: bool,
    #[serde(default)]
    pub exclusive_display: bool,
    #[serde(default = "default_true")]
    pub smart_display: bool,
    #[serde(default)]
    pub static_low_hz: bool,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_true")]
    pub public_enabled: bool,
    #[serde(default)]
    pub file_inbox: String,
}

fn default_true() -> bool {
    true
}

fn default_language() -> String {
    "system".to_string()
}

impl Default for HostPreferences {
    fn default() -> Self {
        Self {
            auto_start: true,
            silent_start: true,
            recover_windows: true,
            session_guardian: true,
            auto_unlock_enabled: false,
            exclusive_display: false,
            smart_display: true,
            static_low_hz: false,
            language: default_language(),
            public_enabled: true,
            file_inbox: default_file_inbox(),
        }
    }
}

pub fn default_file_inbox() -> String {
    if let Ok(profile) = std::env::var("USERPROFILE") {
        if !profile.is_empty() {
            return PathBuf::from(profile)
                .join("Downloads")
                .join("PiuLink")
                .to_string_lossy()
                .to_string();
        }
    }
    local_data_dir()
        .join("PiuLink")
        .join("Inbox")
        .to_string_lossy()
        .to_string()
}

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub root_dir: PathBuf,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self::new(local_data_dir().join("PiuLink").join("RustHost"))
    }
}

impl HostConfig {
    pub fn new(root_dir: PathBuf) -> Self {
        Self { root_dir }
    }

    pub fn host_conf_path(&self) -> PathBuf {
        self.root_dir.join("host.conf")
    }

    pub fn preferences_path(&self) -> PathBuf {
        self.root_dir.join("host-prefs.json")
    }

    pub fn is_valid_base_port(port: u16) -> bool {
        (MIN_PORT..=MAX_PORT).contains(&port)
    }

    pub fn get_configured_http_port(&self) -> u16 {
        let path = self.host_conf_path();
        let Ok(content) = fs::read_to_string(&path) else {
            return DEFAULT_HTTP_PORT;
        };
        let mut last_valid = None;
        for raw in content.lines() {
            let line = raw.trim().trim_start_matches('\u{feff}');
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((key, val)) = line.split_once('=') else {
                continue;
            };
            if key.trim().eq_ignore_ascii_case("port") {
                if let Ok(parsed) = val.trim().parse::<u16>() {
                    if Self::is_valid_base_port(parsed) {
                        last_valid = Some(parsed);
                    }
                }
            }
        }
        last_valid.unwrap_or(DEFAULT_HTTP_PORT)
    }

    pub fn set_configured_http_port(&self, port: Option<u16>) -> Result<()> {
        if let Some(p) = port {
            if !Self::is_valid_base_port(p) {
                bail!("Port must be between {MIN_PORT} and {MAX_PORT}.");
            }
        }
        let path = self.host_conf_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut lines: Vec<String> = if path.is_file() {
            fs::read_to_string(&path)?
                .lines()
                .filter(|raw| {
                    let trimmed = raw.trim();
                    match trimmed.split_once('=') {
                        Some((k, _)) => !k.trim().eq_ignore_ascii_case("port"),
                        None => true,
                    }
                })
                .map(ToOwned::to_owned)
                .collect()
        } else {
            Vec::new()
        };

        if let Some(p) = port {
            lines.push(format!("port = {p}"));
        }

        let content = if lines.is_empty() {
            String::new()
        } else {
            format!("{}\n", lines.join("\n"))
        };

        atomic_write(&path, content.as_bytes())
    }

    fn read_optional_port_key(&self, target_key: &str) -> Option<u16> {
        let path = self.host_conf_path();
        let content = fs::read_to_string(&path).ok()?;
        let mut last_valid = None;
        for raw in content.lines() {
            let line = raw.trim().trim_start_matches('\u{feff}');
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((key, val)) = line.split_once('=') else {
                continue;
            };
            if key.trim().eq_ignore_ascii_case(target_key) {
                if let Ok(parsed) = val.trim().parse::<u16>() {
                    if Self::is_valid_base_port(parsed) {
                        last_valid = Some(parsed);
                    }
                }
            }
        }
        last_valid
    }

    pub fn derived_ports(&self) -> DerivedPorts {
        let mut ports = DerivedPorts::from_http(self.get_configured_http_port());
        if let Some(c) = self.read_optional_port_key("companion_port") {
            ports.companion = c;
        }
        if let Some(ft) = self.read_optional_port_key("file_transfer_port") {
            ports.file_transfer = ft;
        }
        ports
    }

    /// Reads the host's configured `uniqueid` from `<root_dir>/state.json` if present.
    pub fn read_host_unique_id(&self) -> Option<String> {
        let state_path = self.root_dir.join("state.json");
        let bytes = fs::read(&state_path).ok()?;
        let val: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        let id = val
            .get("root")
            .and_then(|r| r.get("uniqueid"))
            .and_then(serde_json::Value::as_str)
            .or_else(|| val.get("uniqueid").and_then(serde_json::Value::as_str))?;
        let trimmed = id.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }

    /// Migrates a legacy `port = 47989` setting in `host.conf` to `DEFAULT_HTTP_PORT` (48989)
    /// when standalone Sunshine is present on the machine, avoiding port collisions.
    /// Returns `Ok(true)` if the file was updated.
    pub fn migrate_legacy_sunshine_port_if_needed(&self) -> Result<bool> {
        if self.get_configured_http_port() != LEGACY_HTTP_PORT {
            return Ok(false);
        }
        if !crate::service_control::is_external_sunshine_service_installed() {
            return Ok(false);
        }
        self.set_configured_http_port(Some(DEFAULT_HTTP_PORT))?;
        Ok(true)
    }

    pub fn load_preferences(&self) -> HostPreferences {
        let path = self.preferences_path();
        let Ok(bytes) = fs::read(&path) else {
            return HostPreferences::default();
        };
        let payload = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        let mut prefs: HostPreferences = serde_json::from_slice(payload).unwrap_or_default();
        if prefs.file_inbox.trim().is_empty() {
            prefs.file_inbox = default_file_inbox();
        }
        prefs
    }

    pub fn save_preferences(&self, prefs: &HostPreferences) -> Result<()> {
        let path = self.preferences_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(prefs)?;
        atomic_write(&path, &bytes)
    }

    pub fn load_static_low_hz(&self) -> bool {
        self.load_preferences().static_low_hz
    }

    pub fn load_recover_windows(&self) -> bool {
        self.load_preferences().recover_windows
    }

    pub fn load_session_guardian(&self) -> bool {
        self.load_preferences().session_guardian
    }

    pub fn load_smart_display(&self) -> bool {
        self.load_preferences().smart_display
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DerivedPorts {
    pub http: u16,
    pub https: u16,
    pub admin: u16,
    pub video: u16,
    pub control: u16,
    pub audio: u16,
    pub rtsp: u16,
    pub companion: u16,
    pub file_transfer: u16,
}

impl DerivedPorts {
    pub fn from_http(http: u16) -> Self {
        Self {
            http,
            https: http.saturating_sub(5),
            admin: http.saturating_add(1),
            video: http.saturating_add(9),
            control: http.saturating_add(10),
            audio: http.saturating_add(11),
            rtsp: http.saturating_add(21),
            companion: COMPANION_PORT,
            file_transfer: FILE_TRANSFER_PORT,
        }
    }
}

/// Atomically replaces `dst` with `src` using `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` on Windows.
pub fn atomic_replace_file(src: &Path, dst: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let src_w: Vec<u16> = src
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dst_w: Vec<u16> = dst
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let ok = unsafe {
            MoveFileExW(
                src_w.as_ptr(),
                dst_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            return Err(err)
                .with_context(|| format!("atomic replace {} -> {}", src.display(), dst.display()));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::rename(src, dst)
            .with_context(|| format!("rename {} -> {}", src.display(), dst.display()))?;
        Ok(())
    }
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::fs::OpenOptions;
    use std::io::Write;
    use uuid::Uuid;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = path.with_file_name(format!(".{file_name}.{}.tmp", Uuid::new_v4().simple()));
    let write_res = (|| -> Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .with_context(|| format!("create temp file {}", tmp.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(0o600))
                .with_context(|| format!("chmod 0600 temp file {}", tmp.display()))?;
        }
        f.write_all(bytes)
            .with_context(|| format!("write temp file {}", tmp.display()))?;
        f.sync_all()
            .with_context(|| format!("sync temp file {}", tmp.display()))?;
        drop(f);
        atomic_replace_file(&tmp, path)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn get_configured_http_port_takes_last_valid_port_line() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-cfg-port-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let cfg = HostConfig::new(dir.clone());
        fs::write(
            cfg.host_conf_path(),
            "port = 49000\n# comment\nport = 49123\nport = 99\n",
        )
        .unwrap();
        assert_eq!(cfg.get_configured_http_port(), 49123);

        // Atomic write overwrites cleanly without leaving .tmp files behind
        cfg.set_configured_http_port(Some(49500)).unwrap();
        assert_eq!(cfg.get_configured_http_port(), 49500);
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_unlock_preference_defaults_off_for_legacy_preferences_and_round_trips() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-cfg-autounlock-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let cfg = HostConfig::new(dir.clone());
        fs::write(cfg.preferences_path(), r#"{"sessionGuardian":false}"#).unwrap();
        assert!(!cfg.load_preferences().auto_unlock_enabled);

        // Legacy autoUnlockAgent alias is respected on read.
        fs::write(cfg.preferences_path(), r#"{"autoUnlockAgent":true}"#).unwrap();
        assert!(cfg.load_preferences().auto_unlock_enabled);

        fs::write(cfg.preferences_path(), r#"{"sessionGuardian":false}"#).unwrap();
        let mut prefs = cfg.load_preferences();
        prefs.auto_unlock_enabled = true;
        cfg.save_preferences(&prefs).unwrap();
        assert!(cfg.load_preferences().auto_unlock_enabled);
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(cfg.preferences_path()).unwrap()).unwrap();
        assert_eq!(saved["autoUnlockEnabled"], serde_json::json!(true));
        assert_eq!(saved["sessionGuardian"], serde_json::json!(false));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_preferences_accepts_utf8_bom() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-cfg-bom-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let cfg = HostConfig::new(dir.clone());
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(br#"{"publicEnabled":true,"staticLowHz":false}"#);
        fs::write(cfg.preferences_path(), bytes).unwrap();
        let prefs = cfg.load_preferences();
        assert!(prefs.public_enabled);
        assert!(!prefs.static_low_hz);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn silent_start_defaults_true_and_respects_explicit_false() {
        assert!(HostPreferences::default().silent_start);

        let dir = std::env::temp_dir().join(format!(
            "piulink-cfg-silent-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let cfg = HostConfig::new(dir.clone());

        // Missing file defaults to true.
        assert!(cfg.load_preferences().silent_start);

        // Legacy file omitting silentStart defaults to true.
        fs::write(cfg.preferences_path(), r#"{"autoStart":true}"#).unwrap();
        assert!(cfg.load_preferences().silent_start);

        // Explicit false is preserved on round-trip.
        fs::write(cfg.preferences_path(), r#"{"silentStart":false}"#).unwrap();
        assert!(!cfg.load_preferences().silent_start);

        let _ = fs::remove_dir_all(&dir);
    }
}
