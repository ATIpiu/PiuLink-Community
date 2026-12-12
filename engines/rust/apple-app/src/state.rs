use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RouteEntry {
    pub id: String,
    pub label: String,
    pub address: String,
    pub use_p2p: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceEntry {
    pub id: String,
    pub name: String,
    pub remark: String,
    pub address: String,
    pub favorite: bool,
    pub paired: bool,
    pub mac_address: Option<String>,
    pub invite_link: Option<String>,
    pub access_marker: bool,
    pub preferred_route_id: Option<String>,
    pub routes: Vec<RouteEntry>,
    pub history: Vec<String>,
    pub apps: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LiveOutput {
    pub key: String,
    pub name: String,
    pub active: bool,
    #[serde(rename = "virtual")]
    pub is_virtual: bool,
    pub capture: bool,
    pub capture_allowed: bool,
    pub remove_allowed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LiveTelemetry {
    pub fps: f64,
    pub rendered_fps: f64,
    pub received_mbps: f64,
    pub loss_percent: f64,
    pub rtt_ms: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LiveStreamState {
    pub active: bool,
    pub current_width: u32,
    pub current_height: u32,
    pub current_fps: u32,
    pub auto_bitrate: bool,
    pub bitrate_kbps: u32,
    pub ceiling_kbps: u32,
    pub muted: bool,
    pub mic_available: bool,
    pub mic_state: String,
    pub local_cursor: bool,
    pub hud: bool,
    pub compact: bool,
    pub fullscreen: bool,
    pub windows_super_screen: Option<bool>,
    pub can_create_virtual_display: bool,
    pub outputs: Vec<LiveOutput>,
    pub telemetry: Option<LiveTelemetry>,
}

impl Default for LiveStreamState {
    fn default() -> Self {
        Self {
            active: false,
            current_width: 2560,
            current_height: 1440,
            current_fps: 120,
            auto_bitrate: true,
            bitrate_kbps: 20_000,
            ceiling_kbps: 50_000,
            muted: false,
            mic_available: true,
            mic_state: "off".into(),
            local_cursor: false,
            hud: false,
            compact: false,
            fullscreen: false,
            windows_super_screen: None,
            can_create_virtual_display: true,
            outputs: vec![LiveOutput {
                key: "a".repeat(64),
                name: "Built-in Retina Display".into(),
                active: true,
                is_virtual: false,
                capture: true,
                capture_allowed: true,
                remove_allowed: false,
            }],
            telemetry: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PendingApproval {
    pub id: String,
    pub device_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AuthorizedDevice {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub trusted: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostSettingsState {
    pub installed: bool,
    pub running: bool,
    pub port: u16,
    pub has_password: bool,
    pub password_enabled: bool,
    pub password_hash_set: bool,
    pub auto_start: bool,
    pub silent_start: bool,
    pub public_direct: bool,
    pub session_guardian: bool,
    pub open_ssh_enabled: bool,
    pub invite_enabled: bool,
    pub invite_link: Option<String>,
    pub input_access_allowed: bool,
    pub screen_access_allowed: bool,
    pub pending_approval: Option<PendingApproval>,
    pub authorized_devices: Vec<AuthorizedDevice>,
    pub virtual_displays: Vec<(u32, u32, u32, u32)>, // (id, w, h, fps)
}

impl Default for HostSettingsState {
    fn default() -> Self {
        Self {
            installed: true,
            running: true,
            port: 48989,
            has_password: false,
            password_enabled: false,
            password_hash_set: false,
            auto_start: false,
            silent_start: false,
            public_direct: false,
            session_guardian: true,
            open_ssh_enabled: false,
            invite_enabled: true,
            invite_link: Some("https://atipiu.org/piulink/join#stub".into()),
            input_access_allowed: true,
            screen_access_allowed: true,
            pending_approval: None,
            authorized_devices: Vec::new(),
            virtual_displays: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppleAppState {
    pub is_ios: bool,
    pub modal: Option<String>,
    pub settings_scope: String,
    pub settings_tab: String,
    pub host_tab: String,
    pub theme: String,
    pub transparent: bool,
    pub reduced_motion: bool,
    pub default_port: u16,
    pub custom_port: Option<u16>,
    pub selected_device_id: Option<String>,
    pub selected_display_id: Option<String>,
    pub awaiting_access: bool,
    pub pairing_in_progress: bool,
    pub connecting: bool,
    pub p2p_connected: bool,
    pub status: String,
    pub form_error: Option<String>,
    pub toast: Option<String>,
    pub last_ssh_url: Option<String>,
    pub last_external_url: Option<String>,
    pub logs_text: String,
    pub engine_path: String,
    pub prefs: BTreeMap<String, serde_json::Value>,
    pub devices: Vec<DeviceEntry>,
    pub host_settings: HostSettingsState,
    pub live_stream: LiveStreamState,
}

impl AppleAppState {
    pub fn new(is_ios: bool) -> Self {
        Self {
            is_ios,
            modal: None,
            settings_scope: "client".into(),
            settings_tab: "stream".into(),
            host_tab: "security".into(),
            theme: "system".into(),
            transparent: true,
            reduced_motion: false,
            default_port: 48989,
            custom_port: None,
            selected_device_id: None,
            selected_display_id: None,
            awaiting_access: false,
            pairing_in_progress: false,
            connecting: false,
            p2p_connected: false,
            status: "就绪".into(),
            form_error: None,
            toast: None,
            last_ssh_url: None,
            last_external_url: None,
            logs_text: "PiuLink Rust Core ready.\n".into(),
            engine_path: String::new(),
            prefs: BTreeMap::new(),
            devices: Vec::new(),
            host_settings: HostSettingsState::default(),
            live_stream: LiveStreamState::default(),
        }
    }
}
