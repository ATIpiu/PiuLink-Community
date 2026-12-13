//! `sunshine.conf` / `piulink-stream-host` configuration persistence and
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

/// Parses and writes `sunshine.conf` (`key = value` lines) while preserving comments,
/// blank lines, and unknown keys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SunshineConfig {
    entries: BTreeMap<String, String>,
    raw_lines: Vec<String>,
}

fn contains_line_injection(s: &str) -> bool {
    s.contains('\r') || s.contains('\n') || s.contains('\0')
}

impl SunshineConfig {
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
            .with_context(|| format!("read sunshine.conf from {}", path.display()))?;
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
            bail!("Invalid sunshine.conf key or value (control/newline characters are forbidden).");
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
                    bail!("Invalid sunshine.conf port: {p}");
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

/// High-level controller for `sunshine.conf` and `piulink-stream-host` lifecycle.
#[derive(Debug, Clone)]
pub struct SunshineController {
    conf_path: PathBuf,
    auth_path: PathBuf,
}

impl SunshineController {
    pub fn new(conf_path: PathBuf, auth_path: PathBuf) -> Self {
        Self {
            conf_path,
            auth_path,
        }
    }

    pub fn conf_path(&self) -> &Path {
        &self.conf_path
    }

    pub fn read_config(&self) -> Result<SunshineConfig> {
        SunshineConfig::load(&self.conf_path)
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
        conf_path: &Path,
        http_port: u16,
    ) -> ServiceCommandPlan {
        ServiceCommandPlan {
            program: binary.to_string(),
            args: vec![
                "--config".to_string(),
                conf_path.display().to_string(),
                "--port".to_string(),
                http_port.to_string(),
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_strips_utf8_bom_and_updates_port_in_place() {
        let mut cfg = SunshineConfig::parse("\u{feff}port = 49123\n");
        assert_eq!(cfg.get("port"), Some("49123"));

        cfg.set("port", "49456").expect("update port in place");
        assert_eq!(cfg.get("port"), Some("49456"));
        assert_eq!(cfg.render(), "port = 49456\n");
    }
}
