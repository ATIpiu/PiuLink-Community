use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RouteEntry {
    pub id: String,
    pub label: String,
    pub address: String,
    pub detail: String,
    pub active: bool,
    pub invite: bool,
    pub use_p2p: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub host_name: String,
    pub remark: String,
    pub address: String,
    pub favorite: bool,
    pub paired: bool,
    pub recent: bool,
    pub authorization_required: bool,
    pub invite: bool,
    pub can_disconnect_p2p: bool,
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
pub struct MenuPosition {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredHost {
    pub name: String,
    pub address: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub name: String,
    pub detail: String,
    pub available: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PromptState {
    pub title: String,
    pub waiting: bool,
    pub host: String,
    pub fingerprint: String,
    pub message: String,
    pub can_request_owner: bool,
    pub confirm: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub remaining_attempts: Option<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DisplayOption {
    pub id: String,
    pub label: String,
    pub selected: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppItem {
    pub name: String,
    pub recent: bool,
    pub favorite: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UpdatesState {
    pub has_offered: bool,
    pub offered_version: Option<String>,
    pub previous_installer: Option<String>,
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
    pub available: bool,
    pub busy: bool,
    pub current_width: u32,
    pub current_height: u32,
    pub current_fps: u32,
    pub auto_bitrate: bool,
    pub bitrate_kbps: u32,
    pub ceiling_kbps: u32,
    pub bitrate_presets_mbps: Vec<u32>,
    pub bitrate_status: String,
    pub resolutions: Vec<String>,
    pub fps_options: Vec<u32>,
    pub display_detail: String,
    pub muted: bool,
    pub mic_available: bool,
    pub mic_state: String,
    pub mic_detail: String,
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
            available: false,
            busy: false,
            current_width: 1920,
            current_height: 1080,
            current_fps: 60,
            auto_bitrate: true,
            bitrate_kbps: 20_000,
            ceiling_kbps: 100_000,
            bitrate_presets_mbps: vec![10, 20, 35, 50, 80],
            bitrate_status: String::new(),
            resolutions: vec![
                "1280x720".into(),
                "1920x1080".into(),
                "2560x1440".into(),
                "3840x2160".into(),
            ],
            fps_options: vec![30, 60, 90, 120, 144, 240],
            display_detail: String::new(),
            muted: false,
            mic_available: true,
            mic_state: "off".into(),
            mic_detail: String::new(),
            local_cursor: true,
            hud: false,
            compact: false,
            fullscreen: false,
            windows_super_screen: None,
            can_create_virtual_display: true,
            outputs: Vec::new(),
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
    pub key: String,
    pub kind: String,
    pub paired_id: String,
    pub fingerprint: String,
    pub name: String,
    pub enabled: bool,
    pub trusted: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VirtualDisplayEntry {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostSummaryState {
    pub available: bool,
    pub running: bool,
    pub changing: bool,
    pub can_start: bool,
    pub machine_name: String,
    pub error: Option<String>,
    pub invite_status: Option<String>,
    pub input_access_allowed: bool,
    pub screen_access_allowed: bool,
    pub checking_permissions: bool,
    pub invite_active: bool,
    pub invite_busy: bool,
    pub invite_link: Option<String>,
    pub invite_qr_size: u32,
    pub invite_qr_path: Option<String>,
    pub active_session_peer: Option<String>,
    pub pending_approval: Option<String>,
    pub pending_approval_id: Option<String>,
    pub pending_approval_can_trust: bool,
}

impl Default for HostSummaryState {
    fn default() -> Self {
        Self {
            available: true,
            running: true,
            changing: false,
            can_start: true,
            machine_name: "PiuLink Mac".into(),
            error: None,
            invite_status: None,
            input_access_allowed: true,
            screen_access_allowed: true,
            checking_permissions: false,
            invite_active: true,
            invite_busy: false,
            invite_link: Some("https://atipiu.org/piulink/join#stub".into()),
            invite_qr_size: 0,
            invite_qr_path: None,
            active_session_peer: None,
            pending_approval: None,
            pending_approval_id: None,
            pending_approval_can_trust: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrustedDeviceItem {
    pub name: String,
    pub fingerprint: String,
    pub created_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PairedDeviceItem {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub trusted: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostTrustedSnapshot {
    pub trusted: Vec<TrustedDeviceItem>,
    pub paired: Vec<PairedDeviceItem>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostSettingsState {
    pub installed: bool,
    pub running: bool,
    pub port: u16,
    pub addresses: Vec<String>,
    pub tailscale_status: String,
    pub has_password: bool,
    pub password_enabled: bool,
    pub password_hash_set: bool,
    pub authorized_device_count: usize,
    pub active_stream_count: usize,
    pub active_session_peer: Option<String>,
    pub fingerprint: String,
    pub virtual_display_status: String,
    pub can_create_virtual_display: bool,
    pub microphone_status: String,
    pub open_ssh_status: String,
    pub auto_start: bool,
    pub silent_start: bool,
    pub allow_public_direct: bool,
    pub public_direct: bool,
    pub session_guardian: bool,
    pub open_ssh_running: bool,
    pub open_ssh_enabled: bool,
    pub ssh_username: String,
    pub ssh_port: u16,
    pub custom_port_enabled: bool,
    pub custom_port: Option<u16>,
    pub companion_status: String,
    pub file_transfer_status: String,
    pub inbox_path: String,
    pub host_language: String,
    pub invite_enabled: bool,
    pub invite_link: Option<String>,
    pub input_access_allowed: bool,
    pub screen_access_allowed: bool,
    pub input_access_status: String,
    pub screen_access_status: String,
    pub pending_approval: Option<PendingApproval>,
    pub authorized_devices: Vec<AuthorizedDevice>,
    pub virtual_displays: Vec<VirtualDisplayEntry>,
    #[serde(default = "default_true")]
    pub super_screen_isolate: bool,
    #[serde(default = "default_true")]
    pub idle_low_fps: bool,
    #[serde(default)]
    pub default_display: String,
    #[serde(default)]
    pub hardware_encoder: String,
    #[serde(default = "default_true")]
    pub unlock_agent_enabled: bool,
    #[serde(default)]
    pub audio_route: String,
    #[serde(default)]
    pub virtual_gamepad_status: String,
}

fn default_true() -> bool {
    true
}

impl Default for HostSettingsState {
    fn default() -> Self {
        Self {
            installed: true,
            running: true,
            port: 48989,
            addresses: vec!["127.0.0.1:48989".into()],
            tailscale_status: String::new(),
            has_password: false,
            password_enabled: false,
            password_hash_set: false,
            authorized_device_count: 0,
            active_stream_count: 0,
            active_session_peer: None,
            fingerprint: "RUSTAPPLECORE".into(),
            virtual_display_status: "支持虚拟显示器（最高 240Hz）".into(),
            can_create_virtual_display: true,
            microphone_status: "就绪".into(),
            open_ssh_status: "已就绪".into(),
            auto_start: false,
            silent_start: false,
            allow_public_direct: true,
            public_direct: true,
            session_guardian: true,
            open_ssh_running: false,
            open_ssh_enabled: false,
            ssh_username: String::new(),
            ssh_port: 22,
            custom_port_enabled: false,
            custom_port: None,
            companion_status: "就绪".into(),
            file_transfer_status: "就绪".into(),
            inbox_path: "~/Downloads/PiuLink".into(),
            host_language: "system".into(),
            invite_enabled: true,
            invite_link: Some("https://atipiu.org/piulink/join#stub".into()),
            input_access_allowed: true,
            screen_access_allowed: true,
            input_access_status: "已授权".into(),
            screen_access_status: "已授权".into(),
            pending_approval: None,
            authorized_devices: Vec::new(),
            virtual_displays: Vec::new(),
            super_screen_isolate: true,
            idle_low_fps: true,
            default_display: "DISPLAY1 · 2560×1440".into(),
            hardware_encoder: "auto".into(),
            unlock_agent_enabled: true,
            audio_route: "auto-surround".into(),
            virtual_gamepad_status: "ViGEm 已就绪".into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StreamSettingsState {
    pub resolution: String,
    pub fps: String,
    pub bitrate: u32,
    pub bitrate_mode: String,
    pub host_gamepad: String,
    pub host_microphone: String,
    pub codec: String,
    pub display_mode: String,
    pub audio_mode: String,
    pub hdr: bool,
    pub yuv444: bool,
    pub color_range: String,
    pub display_scale_percent: u32,
    pub content_adaptive: bool,
    pub hold_quality_on_loss: bool,
    pub gather_windows: bool,
    pub desktop_mouse: bool,
    pub vsync: bool,
    pub frame_pacing: bool,
    pub audio_on_host: bool,
    pub mute_on_blur: bool,
    pub multiple_gamepads: bool,
    pub capture_system_keys: String,
    pub auto_microphone_on_demand: bool,
    pub background_gamepad: bool,
    pub swap_gamepad_face_buttons: bool,
    pub gamepad_deadzone_percent: u32,
    pub mac_clipboard: bool,
    pub share_clipboard: bool,
    pub clipboard_privacy_filter: bool,
    pub virtual_file_drag: bool,
    pub shared_rust: bool,
    pub display_id: String,
    pub engine_path: String,
}

impl Default for StreamSettingsState {
    fn default() -> Self {
        Self {
            resolution: "1920x1080".into(),
            fps: "60".into(),
            bitrate: 20_000,
            bitrate_mode: "balanced".into(),
            host_gamepad: "default".into(),
            host_microphone: "auto".into(),
            codec: "auto".into(),
            display_mode: "windowed".into(),
            audio_mode: "stereo".into(),
            hdr: false,
            yuv444: false,
            color_range: "auto".into(),
            display_scale_percent: 0,
            content_adaptive: false,
            hold_quality_on_loss: false,
            gather_windows: false,
            desktop_mouse: true,
            vsync: true,
            frame_pacing: true,
            audio_on_host: false,
            mute_on_blur: false,
            multiple_gamepads: false,
            capture_system_keys: "fullscreen".into(),
            auto_microphone_on_demand: false,
            background_gamepad: false,
            swap_gamepad_face_buttons: false,
            gamepad_deadzone_percent: 7,
            mac_clipboard: true,
            share_clipboard: true,
            clipboard_privacy_filter: true,
            virtual_file_drag: true,
            shared_rust: true,
            display_id: String::new(),
            engine_path: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppleAppState {
    pub is_ios: bool,
    pub is_mac: bool,
    pub app_store: bool,
    pub version: String,
    pub machine_name: String,
    pub selected: Option<DeviceEntry>,
    pub busy: bool,
    pub error: String,
    pub modal: Option<String>,
    pub active_view: String,
    pub menu: Option<MenuPosition>,
    pub settings_scope: String,
    pub settings_tab: String,
    pub host_tab: String,
    pub theme: String,
    pub transparent: bool,
    pub reduced_motion: bool,
    #[serde(skip)]
    pub user_transparent: bool,
    #[serde(skip)]
    pub system_reduce_transparency: bool,
    #[serde(skip)]
    pub user_reduced_motion: bool,
    #[serde(skip)]
    pub system_reduced_motion: bool,
    pub default_port: u16,
    pub custom_port: Option<u16>,
    pub input_address: Option<String>,
    pub input_revision: u32,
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
    pub diagnostics_summary: String,
    pub logs_text: String,
    pub engine_path: String,
    pub prefs: BTreeMap<String, serde_json::Value>,
    pub devices: Vec<DeviceEntry>,
    pub discovered: Vec<DiscoveredHost>,
    pub history: Vec<HistoryItem>,
    pub prompt: Option<PromptState>,
    pub routes: Vec<RouteEntry>,
    pub displays: Vec<DisplayOption>,
    pub apps_verified: bool,
    pub apps_error: Option<String>,
    pub apps: Vec<AppItem>,
    pub updates: UpdatesState,
    pub host_summary: HostSummaryState,
    pub host_trusted: HostTrustedSnapshot,
    pub host_settings: HostSettingsState,
    pub live_stream: LiveStreamState,
    pub stream: StreamSettingsState,
}

impl AppleAppState {
    pub fn new(is_ios: bool) -> Self {
        Self {
            is_ios,
            is_mac: !is_ios,
            app_store: false,
            version: "0.2.296-rust".into(),
            machine_name: "PiuLink Mac".into(),
            selected: None,
            busy: false,
            error: String::new(),
            modal: None,
            active_view: "home".into(),
            menu: None,
            settings_scope: "client".into(),
            settings_tab: "stream".into(),
            host_tab: "security".into(),
            theme: "dark".into(),
            transparent: true,
            reduced_motion: false,
            user_transparent: true,
            system_reduce_transparency: false,
            user_reduced_motion: false,
            system_reduced_motion: false,
            default_port: 48989,
            custom_port: None,
            input_address: None,
            input_revision: 0,
            selected_device_id: None,
            selected_display_id: None,
            awaiting_access: false,
            pairing_in_progress: false,
            connecting: false,
            p2p_connected: false,
            status: String::new(),
            form_error: None,
            toast: None,
            last_ssh_url: None,
            last_external_url: None,
            diagnostics_summary: "Rust Apple Core 运行正常".into(),
            logs_text: "PiuLink Rust Core ready.\n".into(),
            engine_path: String::new(),
            prefs: BTreeMap::new(),
            devices: Vec::new(),
            discovered: Vec::new(),
            history: Vec::new(),
            prompt: None,
            routes: Vec::new(),
            displays: Vec::new(),
            apps_verified: true,
            apps_error: None,
            apps: vec![AppItem {
                name: "Desktop".into(),
                recent: true,
                favorite: false,
            }],
            updates: UpdatesState::default(),
            host_summary: HostSummaryState::default(),
            host_trusted: HostTrustedSnapshot::default(),
            host_settings: HostSettingsState::default(),
            live_stream: LiveStreamState::default(),
            stream: StreamSettingsState::default(),
        }
    }

    /// Synchronizes derived projection fields (`selected`, `routes`, `host_summary`, `host_trusted`)
    /// so `window.PiuLinkRender(state)` always gets 1:1 canonical Matte Glass state.
    pub fn sync_projections(&mut self) {
        self.transparent = self.user_transparent && !self.system_reduce_transparency;
        self.reduced_motion = self.user_reduced_motion || self.system_reduced_motion;
        self.active_view = if self.modal.as_deref() == Some("settings") {
            if !self.app_store && self.settings_scope == "host" {
                "host".into()
            } else {
                "settings".into()
            }
        } else {
            "home".into()
        };
        for d in &mut self.devices {
            if d.host_name.is_empty() {
                d.host_name = d.name.clone();
            }
            d.name = if d.remark.is_empty() {
                d.host_name.clone()
            } else {
                d.remark.clone()
            };
        }
        for disp in &mut self.displays {
            disp.selected = Some(disp.id.as_str()) == self.selected_display_id.as_deref();
        }
        self.selected = self
            .selected_device_id
            .as_deref()
            .and_then(|id| self.devices.iter().find(|d| d.id == id))
            .cloned();
        self.routes = self
            .selected
            .as_ref()
            .map(|d| d.routes.clone())
            .unwrap_or_default();
        self.host_settings.allow_public_direct = self.host_settings.invite_enabled;
        self.host_settings.public_direct = self.host_settings.invite_enabled;
        self.host_settings.open_ssh_enabled = self.host_settings.open_ssh_running;
        self.host_settings.authorized_device_count = self.host_settings.authorized_devices.len();
        self.host_summary.running = self.host_settings.running;
        self.host_summary.invite_active = self.host_settings.invite_enabled;
        if self.host_summary.invite_link != self.host_settings.invite_link {
            self.host_summary.invite_link = self.host_settings.invite_link.clone();
            self.host_summary.invite_qr_size = 0;
            self.host_summary.invite_qr_path = None;
        }
        if self.host_summary.invite_active {
            if let Some(ref link) = self.host_summary.invite_link {
                if self.host_summary.invite_qr_path.is_none() || self.host_summary.invite_qr_size == 0 {
                    if let Ok((sz, path)) = crate::qr::encode_qr_svg_path(link) {
                        self.host_summary.invite_qr_size = sz;
                        self.host_summary.invite_qr_path = Some(path);
                    }
                }
            }
        } else {
            self.host_summary.invite_qr_size = 0;
            self.host_summary.invite_qr_path = None;
        }
        self.host_summary.active_session_peer = self.host_settings.active_session_peer.clone();
        self.host_summary.input_access_allowed = self.host_settings.input_access_allowed;
        self.host_summary.screen_access_allowed = self.host_settings.screen_access_allowed;
        self.host_summary.pending_approval_can_trust = false;
        if let Some(ref pending) = self.host_settings.pending_approval {
            self.host_summary.pending_approval = Some(pending.device_name.clone());
            self.host_summary.pending_approval_id = Some(pending.id.clone());
        } else {
            self.host_summary.pending_approval = None;
            self.host_summary.pending_approval_id = None;
        }
        self.host_trusted.trusted = self
            .host_settings
            .authorized_devices
            .iter()
            .filter(|d| d.trusted)
            .map(|d| TrustedDeviceItem {
                name: d.name.clone(),
                fingerprint: d.fingerprint.clone(),
                created_at: None,
            })
            .collect();
        self.host_trusted.paired = self
            .host_settings
            .authorized_devices
            .iter()
            .map(|d| PairedDeviceItem {
                id: d.id.clone(),
                name: d.name.clone(),
                enabled: d.enabled,
                trusted: d.trusted,
            })
            .collect();
    }
}
