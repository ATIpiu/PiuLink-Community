//! Wake-on-LAN inspection and `powercfg /devicequery wake_armed` parsing.
//! `parse_wake_armed_devices` matches the `rust-anything` gate-verified `wakeonlan-rs` port.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct WakeOnLanAdapter {
    pub name: String,
    pub description: String,
    pub mac_address: String,
    pub ipv4_addresses: Vec<String>,
    pub is_wake_armed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct WakeOnLanStatus {
    pub adapters: Vec<WakeOnLanAdapter>,
    pub power_query_succeeded: bool,
    pub error: Option<String>,
}

impl WakeOnLanStatus {
    pub fn has_candidate(&self) -> bool {
        !self.adapters.is_empty()
    }

    pub fn has_armed_adapter(&self) -> bool {
        self.adapters.iter().any(|adapter| adapter.is_wake_armed)
    }
}

/// Verified parity with `PiuLink.Host.Core.WakeOnLan.WakeOnLanService.ParseWakeArmedDevices`.
pub fn parse_wake_armed_devices(output: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for raw_line in output.split(['\r', '\n']) {
        let line = raw_line.trim();
        if line.is_empty() || line.eq_ignore_ascii_case("NONE") {
            continue;
        }
        let key = line.to_uppercase();
        if seen.insert(key) {
            result.push(line.to_string());
        }
    }
    result
}

/// Port of `WakeOnLanService.FormatMacAddress`.
pub fn format_mac_address(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "Unavailable".to_string();
    }
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join("-")
}

/// Queries `%SystemRoot%\System32\powercfg.exe /devicequery wake_armed` on Windows.
pub fn inspect_wake_armed_devices() -> Result<Vec<String>, String> {
    if !cfg!(windows) {
        return Ok(Vec::new());
    }
    let root = std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    let powercfg = root.join("System32").join("powercfg.exe");
    let mut cmd = Command::new(&powercfg);
    cmd.args(["/devicequery", "wake_armed"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("Failed to run {}: {e}", powercfg.display()))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Windows could not inspect wake-enabled devices.".to_string()
        } else {
            err
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_wake_armed_devices(&stdout))
}
