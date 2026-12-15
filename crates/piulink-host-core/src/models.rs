//! Core host diagnostic and status models (ported from `PiuLink.Host.Core/Models/`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ComponentState {
    Ready,
    Missing,
    Stopped,
    NeedsAttention,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ComponentHealth {
    pub name: String,
    pub state: ComponentState,
    pub summary: String,
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl ComponentHealth {
    pub fn new(
        name: impl Into<String>,
        state: ComponentState,
        summary: impl Into<String>,
        detail: Option<String>,
    ) -> Self {
        Self {
            name: name.into(),
            state,
            summary: summary.into(),
            detail,
            code: None,
        }
    }

    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }

    pub fn is_ready(&self) -> bool {
        self.state == ComponentState::Ready
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuVendor {
    Unknown,
    Nvidia,
    Amd,
    Intel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct GpuInfo {
    pub name: String,
    pub vendor: GpuVendor,
}

impl GpuInfo {
    pub fn classify(name: impl Into<String>) -> Self {
        let name = name.into();
        let lower = name.to_ascii_lowercase();
        let vendor = if lower.contains("nvidia") || lower.contains("geforce") || lower.contains("rtx") || lower.contains("gtx") {
            GpuVendor::Nvidia
        } else if lower.contains("amd") || lower.contains("radeon") {
            GpuVendor::Amd
        } else if lower.contains("intel") {
            GpuVendor::Intel
        } else {
            GpuVendor::Unknown
        };
        Self { name, vendor }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct HostSnapshot {
    pub checked_at: String,
    pub device_name: String,
    pub windows_version: String,
    pub architecture: String,
    pub gpus: Vec<GpuInfo>,
    pub tailscale: ComponentHealth,
    pub sunshine: ComponentHealth,
    pub tailscale_ip: Option<String>,
    pub sunshine_endpoint: Option<ComponentHealth>,
    pub firewall: Option<ComponentHealth>,
    pub lan_addresses: Vec<String>,
}

impl HostSnapshot {
    pub fn overlay_ready(&self) -> bool {
        self.tailscale.is_ready()
            && self
                .tailscale_ip
                .as_deref()
                .is_some_and(|ip| !ip.trim().is_empty())
    }

    pub fn is_ready(&self) -> bool {
        self.sunshine.is_ready()
            && self
                .sunshine_endpoint
                .as_ref()
                .map_or(true, ComponentHealth::is_ready)
            && (!self.lan_addresses.is_empty() || self.overlay_ready())
    }

    pub fn connection_summary(&self) -> String {
        let mut lines = vec![format!("PiuLink Host: {}", self.device_name)];
        if !self.lan_addresses.is_empty() {
            lines.push(format!("LAN: {}", self.lan_addresses.join(", ")));
        }
        if self.overlay_ready() {
            if let Some(ip) = &self.tailscale_ip {
                lines.push(format!("Tailscale: {ip}"));
            }
        }
        lines.push(if self.is_ready() {
            "Status: Ready".to_string()
        } else {
            "Status: Not ready — run diagnostics".to_string()
        });
        lines.join("\n")
    }
}
