use crate::companion::CompanionDisplay;
use serde::{Deserialize, Serialize};

pub const MANAGED_VIRTUAL_DISPLAY_ID: &str = "2be77985-808d-4ab4-8d1a-4428aa45642c";
pub const DPI_SCALE_PERCENTS: &[u32] = &[100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplaySelectionRequest {
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default, alias = "deviceId")]
    pub display_id: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default, alias = "fps", alias = "refreshHz")]
    pub refresh_rate: Option<u32>,
    #[serde(default)]
    pub enable_virtual_display: Option<bool>,
    #[serde(default, alias = "exclusive")]
    pub exclusive_display: Option<bool>,
    #[serde(default)]
    pub gather_windows: Option<bool>,
    #[serde(default)]
    pub scale_percent: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplaySelectionOutcome {
    pub selected_display_id: String,
    pub gathered_windows: usize,
    pub applied_mode: bool,
    #[serde(default)]
    pub applied_scale_percent: Option<u32>,
    pub displays: Vec<CompanionDisplay>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayScaleInfo {
    pub current_percent: u32,
    pub recommended_percent: u32,
    pub supported_percents: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopModeSnapshot {
    pub windows_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub modes: Vec<(u32, u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuperScreenOutcome {
    pub active_display_id: String,
    pub windows_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub displays: Vec<CompanionDisplay>,
}
