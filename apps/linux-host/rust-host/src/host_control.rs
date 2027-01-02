//! `host.conf` / `piulink-stream-host` configuration persistence and
//! systemd user service lifecycle control.

use crate::host_state::{is_valid_custom_port, write_atomic_private, DEFAULT_HTTP_PORT};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const SYSTEMD_USER_UNIT: &str = "piulink-host.service";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LifecycleAction {
    Start,
    Stop,
    Restart,
    Reload,
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceCommandPlan {
    pub program: String,
    pub args: Vec<String>,
}

/// Parses and writes `host.conf` (`key = value` lines) while preserving comments,
/// blank lines, and unknown keys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostEngineConfig {
    entries: BTreeMap<String, String>,
    raw_lines: Vec<String>,
}

fn contains_line_injection(s: &str) -> bool {
    s.contains('\r') || s.contains('\n') || s.contains('\0')
}

impl HostEngineConfig {
    pub fn parse(raw: &str) -> Self {
        let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        let mut entries = BTreeMap::new();
        let mut raw_lines = Vec::new();
        for line in raw.lines() {
            raw_lines.push(line.to_string());
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim();
                let val = v.trim();
                if !key.is_empty() {
                    entries.insert(key.to_string(), val.to_string());
                }
            }
        }
        Self { entries, raw_lines }
    }

    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("read host.conf from {}", path.display()))?;
        Ok(Self::parse(&raw))
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(String::as_str)
    }

    pub fn set(&mut self, key: impl Into<String>, value: impl Into<String>) -> Result<()> {
        let key = key.into();
        let value = value.into();
        let key_trim = key.trim();
        if key_trim.is_empty()
            || key_trim.contains('=')
            || key_trim.starts_with('#')
            || key_trim.starts_with(';')
            || contains_line_injection(&key)
            || contains_line_injection(&value)
        {
            bail!("Invalid host.conf key or value (control/newline characters are forbidden).");
        }
        let key_str = key_trim.to_string();
        let val_str = value.trim().to_string();
        self.entries.insert(key_str.clone(), val_str.clone());

        let formatted = format!("{key_str} = {val_str}");
        let mut replaced = false;
        for line in &mut self.raw_lines {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
                continue;
            }
            if let Some((k, _)) = trimmed.split_once('=') {
                if k.trim() == key_str {
                    *line = formatted.clone();
                    replaced = true;
                }
            }
        }
        if !replaced {
            self.raw_lines.push(formatted);
        }
        Ok(())
    }

    pub fn remove(&mut self, key: &str) -> Option<String> {
        let removed = self.entries.remove(key);
        if removed.is_some() {
            self.raw_lines.retain(|line| {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
                    return true;
                }
                trimmed
                    .split_once('=')
                    .map(|(k, _)| k.trim() != key)
                    .unwrap_or(true)
            });
        }
        removed
    }

    pub fn configured_port(&self) -> u16 {
        self.get("port")
            .and_then(|v| v.parse::<u16>().ok())
            .filter(|&p| is_valid_custom_port(p))
            .unwrap_or(DEFAULT_HTTP_PORT)
    }

    pub fn set_port(&mut self, port: Option<u16>) -> Result<()> {
        match port {
            Some(p) => {
                if !is_valid_custom_port(p) {
                    bail!("Invalid host.conf port: {p}");
                }
                self.set("port", p.to_string())?;
            }
            None => {
                self.set("port", DEFAULT_HTTP_PORT.to_string())?;
            }
        }
        Ok(())
    }

    pub fn render(&self) -> String {
        if self.raw_lines.is_empty() {
            let mut out = String::new();
            for (k, v) in &self.entries {
                out.push_str(k);
                out.push_str(" = ");
                out.push_str(v);
                out.push('\n');
            }
            return out;
        }
        let mut out = self.raw_lines.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        out
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write_atomic_private(path, self.render().as_bytes())
    }
}

/// Only the local user may explicitly enable display-lease takeover.
pub fn allows_session_takeover(profile: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::io::Read;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let Ok(file) = fs::OpenOptions::new().read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(profile.join("host.conf")) else { return false };
        let Ok(meta) = file.metadata() else { return false };
        if !meta.is_file() || meta.mode() & 0o022 != 0 ||
            (meta.uid() != unsafe { libc::geteuid() } && meta.uid() != 0) { return false; }
        let mut raw = String::new();
        if file.take(1_048_577).read_to_string(&mut raw).is_err() || raw.len() > 1_048_576 {
            return false;
        }
        HostEngineConfig::parse(&raw).get("allow_session_takeover") == Some("on")
    }
    #[cfg(not(unix))]
    { let _ = profile; false }
}

/// High-level controller for `host.conf` and `piulink-stream-host` lifecycle.
#[derive(Debug, Clone)]
pub struct HostController {
    conf_path: PathBuf,
    auth_path: PathBuf,
}

impl HostController {
    pub fn new(conf_path: PathBuf, auth_path: PathBuf) -> Self {
        Self {
            conf_path,
            auth_path,
        }
    }

    pub fn conf_path(&self) -> &Path {
        &self.conf_path
    }

    pub fn read_config(&self) -> Result<HostEngineConfig> {
        HostEngineConfig::load(&self.conf_path)
    }

    pub fn persist_port(&self, port: Option<u16>) -> Result<u16> {
        let mut cfg = self.read_config()?;
        cfg.set_port(port)?;
        cfg.save(&self.conf_path)?;
        Ok(cfg.configured_port())
    }

    pub fn read_engine_auth(&self) -> Result<(String, String)> {
        let raw = fs::read_to_string(&self.auth_path)
            .with_context(|| format!("read engine-auth at {}", self.auth_path.display()))?;
        let mut lines = raw.lines();
        let user = lines.next().unwrap_or("").trim().to_string();
        let pass = lines.next().unwrap_or("").trim().to_string();
        if user.is_empty() || pass.is_empty() {
            bail!("Engine control credentials are missing. Run the Host setup first.");
        }
        Ok((user, pass))
    }

    pub fn write_engine_auth(&self, username: &str, password: &str) -> Result<()> {
        if contains_line_injection(username) || contains_line_injection(password) {
            bail!("Engine auth credentials must not contain CR/LF/NUL characters.");
        }
        if username.trim().is_empty() || password.trim().is_empty() {
            bail!("Engine auth username and password must be non-empty.");
        }
        let body = format!("{}\n{}\n", username.trim(), password.trim());
        write_atomic_private(&self.auth_path, body.as_bytes())
    }

    pub fn admin_endpoint(active_http_port: u16) -> String {
        format!("https://127.0.0.1:{}/", active_http_port.saturating_add(1))
    }

    pub fn plan_systemd_action(action: LifecycleAction) -> ServiceCommandPlan {
        let verb = match action {
            LifecycleAction::Start => "start",
            LifecycleAction::Stop => "stop",
            LifecycleAction::Restart => "restart",
            LifecycleAction::Reload => "reload",
            LifecycleAction::Status => "status",
        };
        ServiceCommandPlan {
            program: "systemctl".to_string(),
            args: vec![
                "--user".to_string(),
                verb.to_string(),
                SYSTEMD_USER_UNIT.to_string(),
            ],
        }
    }

    pub fn plan_stream_host_launch(
        binary: &str,
        profile_dir: &Path,
        http_port: u16,
        host_name: &str,
    ) -> ServiceCommandPlan {
        ServiceCommandPlan {
            program: binary.to_string(),
            args: vec![
                profile_dir.display().to_string(),
                http_port.to_string(),
                host_name.to_string(),
            ],
        }
    }
}

/// Resolves the pure-Rust `piulink-stream-host` binary path.
pub fn resolve_stream_host_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("PIULINK_STREAM_HOST") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in ["piulink-stream-host", "piulink-stream-host.exe"] {
                let sibling = dir.join(name);
                if sibling.is_file() {
                    return Some(sibling);
                }
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let local_bin = PathBuf::from(home).join(".local/bin/piulink-stream-host");
        if local_bin.is_file() {
            return Some(local_bin);
        }
    }
    let usr_bin = PathBuf::from("/usr/bin/piulink-stream-host");
    if usr_bin.is_file() {
        return Some(usr_bin);
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in ["piulink-stream-host", "piulink-stream-host.exe"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

pub fn find_binary_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn validate_session_mode(mode: &str) -> Result<&'static str> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "desktop" => Ok("desktop"),
        "niri" => Ok("niri"),
        "headless" => Ok("headless"),
        other => bail!("Invalid session mode '{other}'. Expected: desktop, niri, or headless."),
    }
}

pub fn read_session_mode(config_dir: &Path) -> String {
    let path = config_dir.join("session-mode");
    fs::read_to_string(&path)
        .ok()
        .and_then(|raw| validate_session_mode(&raw).ok())
        .unwrap_or("desktop")
        .to_string()
}

pub fn write_session_mode(config_dir: &Path, mode: &str) -> Result<String> {
    let valid = validate_session_mode(mode)?;
    let path = config_dir.join("session-mode");
    write_atomic_private(&path, format!("{valid}\n").as_bytes())?;
    Ok(valid.to_string())
}

pub fn validate_headless_size(raw: &str) -> Result<(u32, u32)> {
    let trimmed = raw.trim();
    let Some((w_str, h_str)) = trimmed.split_once('x') else {
        bail!("Expected WIDTHxHEIGHT (e.g. 1920x1080).");
    };
    let w: u32 = w_str
        .parse()
        .map_err(|_| anyhow::anyhow!("Invalid width in '{trimmed}'."))?;
    let h: u32 = h_str
        .parse()
        .map_err(|_| anyhow::anyhow!("Invalid height in '{trimmed}'."))?;
    if !(100..=8192).contains(&w)
        || !(100..=8192).contains(&h)
        || u64::from(w) * u64::from(h) > 33_554_432
    {
        bail!("Expected WIDTHxHEIGHT between 100 and 8192 per side, up to 32 megapixels.");
    }
    Ok((w, h))
}

pub fn validate_gamepad_mode(raw: &str) -> Result<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok("auto"),
        "xone" => Ok("xone"),
        "ds5" => Ok("ds5"),
        "switch" => Ok("switch"),
        "off" => Ok("off"),
        other => bail!("Invalid gamepad mode '{other}'. Expected auto, xone, ds5, switch, or off."),
    }
}

pub fn validate_on_off(raw: &str) -> Result<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" => Ok("on"),
        "off" | "false" | "0" => Ok("off"),
        other => bail!("Invalid flag '{other}'. Expected on or off."),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostAppEntry {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmd: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostAppsCatalog {
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub apps: Vec<HostAppEntry>,
}

impl Default for HostAppsCatalog {
    fn default() -> Self {
        Self {
            env: BTreeMap::new(),
            apps: vec![
                HostAppEntry {
                    name: "Desktop".to_string(),
                    cmd: None,
                },
                HostAppEntry {
                    name: "Terminal".to_string(),
                    cmd: Some("xterm".to_string()),
                },
            ],
        }
    }
}

pub fn load_or_default_apps(sunshine_dir: &Path) -> HostAppsCatalog {
    let path = sunshine_dir.join("apps.json");
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(parsed) = serde_json::from_str::<HostAppsCatalog>(&raw) {
            if !parsed.apps.is_empty() {
                return parsed;
            }
        }
    }
    HostAppsCatalog::default()
}

pub fn ensure_default_apps_file(sunshine_dir: &Path) -> Result<PathBuf> {
    let path = sunshine_dir.join("apps.json");
    if !path.exists() {
        let json = serde_json::to_string_pretty(&HostAppsCatalog::default())?;
        write_atomic_private(&path, format!("{json}\n").as_bytes())?;
    }
    Ok(path)
}

pub fn render_systemd_user_unit(exec_bin: &Path) -> String {
    let escaped = exec_bin
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!(
        "[Unit]\n\
         Description=PiuLink Host for Linux (Pure Rust Integrated Suite)\n\
         PartOf=graphical-session.target\n\
         After=graphical-session.target pipewire-pulse.service\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStartPre=-\"{escaped}\" repair-desktop\n\
         ExecStart=\"{escaped}\" run\n\
         KillMode=control-group\n\
         Restart=on-failure\n\
         RestartSec=3\n\
         TimeoutStopSec=15\n\
         UMask=0077\n\
         \n\
         [Install]\n\
         WantedBy=graphical-session.target\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_strips_utf8_bom_and_updates_port_in_place() {
        let mut cfg = HostEngineConfig::parse("\u{feff}port = 49123\n");
        assert_eq!(cfg.get("port"), Some("49123"));

        cfg.set("port", "49456").expect("update port in place");
        assert_eq!(cfg.get("port"), Some("49456"));
        assert_eq!(cfg.render(), "port = 49456\n");
    }

    #[test]
    fn render_systemd_user_unit_quotes_exec_start_with_spaces() {
        let unit = render_systemd_user_unit(Path::new("/home/My User/.local/bin/piulink-linux-host"));
        assert!(unit.contains("PartOf=graphical-session.target\n"));
        assert!(unit.contains("WantedBy=graphical-session.target\n"));
        assert!(unit.contains("ExecStart=\"/home/My User/.local/bin/piulink-linux-host\" run\n"));
    }
}
