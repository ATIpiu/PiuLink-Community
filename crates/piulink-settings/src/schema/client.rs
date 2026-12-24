//! Client namespace types (`G-Client`, `H-Profile` host entries, `T-Preset` pools, client `S-Vault` refs).

use crate::error::{Result, SettingsError};
use crate::schema::profile::HostStreamProfile;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

pub const DEFAULT_HTTP_PORT: u16 = 48989;
pub const DEFAULT_HTTPS_PORT: u16 = 48984;
pub const DEFAULT_COMPANION_PORT: u16 = 48011;
pub const DEFAULT_FILE_TRANSFER_PORT: u16 = 48012;

pub fn default_rendezvous_servers() -> Vec<String> {
    vec![
        "https://47.93.41.226:8443/piulink/".to_string(),
        "https://atipiu.org:8443/piulink/".to_string(),
    ]
}

fn default_true() -> bool {
    true
}

fn default_system() -> String {
    "system".to_string()
}

fn default_http_port() -> u16 {
    DEFAULT_HTTP_PORT
}

fn default_https_port() -> u16 {
    DEFAULT_HTTPS_PORT
}

fn default_companion_port() -> u16 {
    DEFAULT_COMPANION_PORT
}

fn default_file_transfer_port() -> u16 {
    DEFAULT_FILE_TRANSFER_PORT
}

fn default_background_timeout_minutes() -> u32 {
    15
}

fn default_audio_sink() -> String {
    "default".to_string()
}

fn default_esc_menu_key() -> String {
    "ESC".to_string()
}

fn default_gc_button_home_mapping() -> String {
    "guide".to_string()
}

fn default_font_size() -> u32 {
    12
}

fn default_bg_opacity_percent() -> u32 {
    47
}

fn default_vibrate_fallback_strength() -> u32 {
    100
}

fn default_audio_vibration_strength() -> u32 {
    60
}

fn default_audio_vibration_scene_mode() -> String {
    "game_movie".to_string()
}

fn default_client_identity_key_alias() -> String {
    "piulink.client.mtls.v1".to_string()
}

fn default_ssh_device_key_alias() -> String {
    "piulink.client.ssh.v1".to_string()
}

/// Client namespace containing `global`, `defaults`, `hosts`, and `presets`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientNamespace {
    /// Tier `G-Client`: Shared across all controlled hosts on this client device.
    #[serde(default)]
    pub global: ClientGlobalSettings,
    /// Base template inherited by newly added hosts and any unset fields in `client.hosts[i].settings`.
    #[serde(default)]
    pub defaults: HostStreamProfile,
    /// Tier `H-Profile`: Isolated per-controlled-host entries keyed by `hostUuid`.
    #[serde(default)]
    pub hosts: Vec<ControlledHostEntry>,
    /// Tier `T-Preset`: Reusable key-mapping, shortcut bar, right dock, and virtual controller presets.
    #[serde(default)]
    pub presets: ClientPresetPools,
}

impl ClientNamespace {
    pub fn validate(&self) -> Result<()> {
        self.global.validate()?;
        self.defaults.validate()?;
        self.presets.validate()?;

        let mut seen = HashSet::with_capacity(self.hosts.len());
        for host in &self.hosts {
            if host.host_uuid.trim().is_empty() {
                return Err(SettingsError::Validation(
                    "client.hosts[].hostUuid must not be empty".into(),
                ));
            }
            if !seen.insert(host.host_uuid.as_str()) {
                return Err(SettingsError::Validation(format!(
                    "duplicate hostUuid '{}' in client.hosts",
                    host.host_uuid
                )));
            }
            host.validate()?;
        }
        Ok(())
    }

    /// Find an immutable reference to a controlled host entry by `hostUuid`.
    pub fn find_host(&self, host_uuid: &str) -> Option<&ControlledHostEntry> {
        self.hosts.iter().find(|h| h.host_uuid == host_uuid)
    }

    /// Find a mutable reference to a controlled host entry by `hostUuid`.
    pub fn find_host_mut(&mut self, host_uuid: &str) -> Option<&mut ControlledHostEntry> {
        self.hosts.iter_mut().find(|h| h.host_uuid == host_uuid)
    }

    /// Upsert a controlled host entry by `hostUuid`.
    pub fn upsert_host(&mut self, entry: ControlledHostEntry) {
        if let Some(existing) = self.find_host_mut(&entry.host_uuid) {
            *existing = entry;
        } else {
            self.hosts.push(entry);
        }
    }

    /// Patch ONLY a single host's sparse `settings` override atomically in memory.
    /// Runs `patch_fn` on a cloned candidate and validates it before committing back so
    /// a validation error never leaves dirty/invalid state in `self`.
    /// Guarantees `client.defaults` and all other hosts remain completely untouched.
    pub fn patch_host_settings<F>(&mut self, host_uuid: &str, patch_fn: F) -> Result<()>
    where
        F: FnOnce(&mut HostStreamProfile),
    {
        let host = self
            .find_host_mut(host_uuid)
            .ok_or_else(|| SettingsError::HostNotFound(host_uuid.to_string()))?;
        let mut candidate = host.settings.clone();
        patch_fn(&mut candidate);
        candidate.validate()?;
        host.settings = candidate;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    System,
    Light,
    #[default]
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundImageType {
    #[default]
    Default,
    Custom,
    Api,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HudMode {
    #[default]
    Off,
    Simple,
    Detailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PerfOverlayOrientation {
    Horizontal,
    #[default]
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PerfOverlayPosition {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VibrationMode {
    #[default]
    Auto,
    ControllerOnly,
    DeviceOnly,
    Cooperative,
}

/// Performance overlay HUD visual preferences (`client.global.perfOverlay`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PerfOverlaySettings {
    #[serde(default)]
    pub orientation: PerfOverlayOrientation,
    #[serde(default)]
    pub position: PerfOverlayPosition,
    #[serde(default)]
    pub locked: bool,
    #[serde(default = "default_font_size")]
    pub font_size: u32,
    #[serde(default = "default_bg_opacity_percent")]
    pub bg_opacity_percent: u32,
    #[serde(default)]
    pub items: Vec<String>,
}

impl Default for PerfOverlaySettings {
    fn default() -> Self {
        Self {
            orientation: PerfOverlayOrientation::Vertical,
            position: PerfOverlayPosition::TopRight,
            locked: false,
            font_size: 12,
            bg_opacity_percent: 47,
            items: Vec::new(),
        }
    }
}

impl PerfOverlaySettings {
    pub fn validate(&self) -> Result<()> {
        if !(8..=24).contains(&self.font_size) {
            return Err(SettingsError::Validation(format!(
                "perfOverlay.fontSize {} out of range 8..=24",
                self.font_size
            )));
        }
        if self.bg_opacity_percent > 100 {
            return Err(SettingsError::Validation(format!(
                "perfOverlay.bgOpacityPercent {} out of range 0..=100",
                self.bg_opacity_percent
            )));
        }
        Ok(())
    }
}

/// Local client hardware & decoder preferences (`client.global.localDeviceHardware`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalDeviceHardwareSettings {
    #[serde(default = "default_true")]
    pub shared_rust_engine: bool,
    #[serde(default)]
    pub engine_path: String,
    #[serde(default)]
    pub reduce_device_refresh_rate: bool,
    #[serde(default)]
    pub decoder_buffer_count: u32,
    #[serde(default)]
    pub enable_sync_decode: bool,
    #[serde(default)]
    pub enable_vrr: bool,
    #[serde(default)]
    pub performance_mode: bool,
    #[serde(default)]
    pub usb_driver_enabled: bool,
    #[serde(default)]
    pub usb_bind_all: bool,
    #[serde(default)]
    pub force_usb_driver_only: bool,
    #[serde(default)]
    pub ddk_high_speed_polling: bool,
    #[serde(default)]
    pub usb_forwarding_enabled: bool,
    #[serde(default = "default_true")]
    pub enable_vibration: bool,
    #[serde(default)]
    pub vibration_mode: VibrationMode,
    #[serde(default = "default_vibrate_fallback_strength")]
    pub vibrate_fallback_strength: u32,
    #[serde(default)]
    pub enable_audio_vibration: bool,
    #[serde(default = "default_audio_vibration_strength")]
    pub audio_vibration_strength: u32,
    #[serde(default = "default_audio_vibration_scene_mode")]
    pub audio_vibration_scene_mode: String,
    #[serde(default = "default_true")]
    pub bt_mouse_support: bool,
}

impl Default for LocalDeviceHardwareSettings {
    fn default() -> Self {
        Self {
            shared_rust_engine: true,
            engine_path: String::new(),
            reduce_device_refresh_rate: false,
            decoder_buffer_count: 0,
            enable_sync_decode: false,
            enable_vrr: false,
            performance_mode: false,
            usb_driver_enabled: false,
            usb_bind_all: false,
            force_usb_driver_only: false,
            ddk_high_speed_polling: false,
            usb_forwarding_enabled: false,
            enable_vibration: true,
            vibration_mode: VibrationMode::Auto,
            vibrate_fallback_strength: 100,
            enable_audio_vibration: false,
            audio_vibration_strength: 60,
            audio_vibration_scene_mode: default_audio_vibration_scene_mode(),
            bt_mouse_support: true,
        }
    }
}

impl LocalDeviceHardwareSettings {
    pub fn validate(&self) -> Result<()> {
        if self.decoder_buffer_count > 8 {
            return Err(SettingsError::Validation(format!(
                "localDeviceHardware.decoderBufferCount {} out of range 0..=8",
                self.decoder_buffer_count
            )));
        }
        if self.vibrate_fallback_strength > 200 {
            return Err(SettingsError::Validation(format!(
                "localDeviceHardware.vibrateFallbackStrength {} out of range 0..=200",
                self.vibrate_fallback_strength
            )));
        }
        if self.audio_vibration_strength > 100 {
            return Err(SettingsError::Validation(format!(
                "localDeviceHardware.audioVibrationStrength {} out of range 0..=100",
                self.audio_vibration_strength
            )));
        }
        Ok(())
    }
}

/// Update & announcement state (`client.global.notices`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientNotices {
    #[serde(default)]
    pub skipped_update_version: Option<String>,
    #[serde(default)]
    pub dismissed_announcement_ids: Vec<String>,
    #[serde(default)]
    pub host_onboarding_completed: bool,
    #[serde(default)]
    pub developer_mode: bool,
}

/// Tier `S-Vault`: OS Keystore/Keychain/DPAPI/HUKS aliases for client secrets.
/// Raw private keys must never be stored in `settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientVaultRefs {
    #[serde(default = "default_client_identity_key_alias")]
    pub client_identity_key_alias: String,
    #[serde(default = "default_ssh_device_key_alias")]
    pub ssh_device_key_alias: String,
}

impl Default for ClientVaultRefs {
    fn default() -> Self {
        Self {
            client_identity_key_alias: default_client_identity_key_alias(),
            ssh_device_key_alias: default_ssh_device_key_alias(),
        }
    }
}

/// Tier `G-Client`: Global client settings shared across all controlled hosts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientGlobalSettings {
    #[serde(default = "default_system")]
    pub language: String,
    #[serde(default)]
    pub theme: Theme,
    #[serde(default = "default_true")]
    pub matte_transparent: bool,
    #[serde(default)]
    pub reduced_motion: bool,
    #[serde(default)]
    pub small_icon_mode: bool,
    #[serde(default)]
    pub background_image_type: BackgroundImageType,
    #[serde(default)]
    pub background_image_url: String,
    #[serde(default = "default_true")]
    pub tray_silent_start: bool,
    #[serde(default = "default_http_port")]
    pub default_http_port: u16,
    #[serde(default = "default_rendezvous_servers")]
    pub rendezvous_servers: Vec<String>,
    #[serde(default = "default_true")]
    pub direct_invite_network: bool,
    #[serde(default = "default_true")]
    pub precheck_saved_hosts: bool,
    #[serde(default)]
    pub enable_stun: bool,
    #[serde(default = "default_true")]
    pub p2p_background_keepalive: bool,
    #[serde(default = "default_background_timeout_minutes")]
    pub background_timeout_minutes: u32,
    #[serde(default = "default_true")]
    pub enable_background_task: bool,
    #[serde(default)]
    pub resume_stream_on_foreground: bool,
    #[serde(default = "default_audio_sink")]
    pub audio_sink: String,
    #[serde(default)]
    pub enable_audio_fx: bool,
    #[serde(default)]
    pub enable_spatializer: bool,
    #[serde(default)]
    pub mute_on_focus_loss: bool,
    #[serde(default = "default_true")]
    pub clipboard_privacy_filter: bool,
    #[serde(default)]
    pub hud_mode: HudMode,
    #[serde(default)]
    pub perf_overlay: PerfOverlaySettings,
    #[serde(default)]
    pub post_stream_latency_toast: bool,
    #[serde(default)]
    pub disable_warnings: bool,
    #[serde(default = "default_true")]
    pub show_reminder_dialogs: bool,
    #[serde(default)]
    pub keyboard_interceptor: bool,
    #[serde(default = "default_true")]
    pub enable_esc_menu: bool,
    #[serde(default = "default_esc_menu_key")]
    pub esc_menu_key: String,
    #[serde(default = "default_true")]
    pub enable_start_key_menu: bool,
    #[serde(default = "default_gc_button_home_mapping")]
    pub gc_button_home_mapping: String,
    #[serde(default)]
    pub local_device_hardware: LocalDeviceHardwareSettings,
    #[serde(default)]
    pub notices: ClientNotices,
    #[serde(default)]
    pub vault_refs: ClientVaultRefs,
}

impl Default for ClientGlobalSettings {
    fn default() -> Self {
        Self {
            language: default_system(),
            theme: Theme::Dark,
            matte_transparent: true,
            reduced_motion: false,
            small_icon_mode: false,
            background_image_type: BackgroundImageType::Default,
            background_image_url: String::new(),
            tray_silent_start: true,
            default_http_port: DEFAULT_HTTP_PORT,
            rendezvous_servers: default_rendezvous_servers(),
            direct_invite_network: true,
            precheck_saved_hosts: true,
            enable_stun: false,
            p2p_background_keepalive: true,
            background_timeout_minutes: 15,
            enable_background_task: true,
            resume_stream_on_foreground: false,
            audio_sink: default_audio_sink(),
            enable_audio_fx: false,
            enable_spatializer: false,
            mute_on_focus_loss: false,
            clipboard_privacy_filter: true,
            hud_mode: HudMode::Off,
            perf_overlay: PerfOverlaySettings::default(),
            post_stream_latency_toast: false,
            disable_warnings: false,
            show_reminder_dialogs: true,
            keyboard_interceptor: false,
            enable_esc_menu: true,
            esc_menu_key: default_esc_menu_key(),
            enable_start_key_menu: true,
            gc_button_home_mapping: default_gc_button_home_mapping(),
            local_device_hardware: LocalDeviceHardwareSettings::default(),
            notices: ClientNotices::default(),
            vault_refs: ClientVaultRefs::default(),
        }
    }
}

impl ClientGlobalSettings {
    pub fn validate(&self) -> Result<()> {
        if !(1024..=65514).contains(&self.default_http_port) {
            return Err(SettingsError::Validation(format!(
                "client.global.defaultHttpPort {} out of range 1024..=65514",
                self.default_http_port
            )));
        }
        if self.background_timeout_minutes > 1440 {
            return Err(SettingsError::Validation(format!(
                "client.global.backgroundTimeoutMinutes {} out of range 0..=1440",
                self.background_timeout_minutes
            )));
        }
        self.perf_overlay.validate()?;
        self.local_device_hardware.validate()?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PairState {
    #[default]
    NotPaired,
    Paired,
    PinWrong,
    Revoked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PreferredRoute {
    #[default]
    Auto,
    Lan,
    Wan,
    Manual,
    Ipv6,
    P2p,
}

/// Network endpoints and port routing for a controlled host (`client.hosts[i].routing`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostRouting {
    #[serde(default)]
    pub local_address: Option<String>,
    #[serde(default)]
    pub remote_address: Option<String>,
    #[serde(default)]
    pub manual_address: Option<String>,
    #[serde(default)]
    pub ipv6_address: Option<String>,
    #[serde(default)]
    pub preferred_route: PreferredRoute,
    #[serde(default)]
    pub saved_routes: Vec<String>,
    #[serde(default)]
    pub mac_address: Option<String>,
    #[serde(default = "default_http_port")]
    pub http_port: u16,
    #[serde(default = "default_https_port")]
    pub https_port: u16,
    #[serde(default = "default_companion_port")]
    pub companion_port: u16,
    #[serde(default = "default_file_transfer_port")]
    pub file_transfer_port: u16,
}

impl Default for HostRouting {
    fn default() -> Self {
        Self {
            local_address: None,
            remote_address: None,
            manual_address: None,
            ipv6_address: None,
            preferred_route: PreferredRoute::Auto,
            saved_routes: Vec::new(),
            mac_address: None,
            http_port: DEFAULT_HTTP_PORT,
            https_port: DEFAULT_HTTPS_PORT,
            companion_port: DEFAULT_COMPANION_PORT,
            file_transfer_port: DEFAULT_FILE_TRANSFER_PORT,
        }
    }
}

impl HostRouting {
    pub fn validate(&self) -> Result<()> {
        if !(1024..=65514).contains(&self.http_port) {
            return Err(SettingsError::Validation(format!(
                "routing.httpPort {} out of range 1024..=65514",
                self.http_port
            )));
        }
        if !(1024..=65514).contains(&self.https_port) {
            return Err(SettingsError::Validation(format!(
                "routing.httpsPort {} out of range 1024..=65514",
                self.https_port
            )));
        }
        if self.companion_port < 1024 {
            return Err(SettingsError::Validation(format!(
                "routing.companionPort {} out of range 1024..=65535",
                self.companion_port
            )));
        }
        if self.file_transfer_port < 1024 {
            return Err(SettingsError::Validation(format!(
                "routing.fileTransferPort {} out of range 1024..=65535",
                self.file_transfer_port
            )));
        }
        Ok(())
    }
}

/// Tier `S-Vault` per-host secret pointers (fingerprints & OS vault keys; zero plaintext secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlledHostVaultRefs {
    #[serde(default)]
    pub pinned_server_cert_sha256: Option<String>,
    #[serde(default)]
    pub access_credential_vault_key: Option<String>,
    #[serde(default)]
    pub auto_unlock_vault_key: Option<String>,
    #[serde(default)]
    pub invite_ticket_vault_key: Option<String>,
    #[serde(default)]
    pub ssh_host_fingerprint: Option<String>,
}

/// Per-host application catalog preferences (`client.hosts[i].appCatalogPrefs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppCatalogPrefs {
    #[serde(default)]
    pub favorite_app_ids: Vec<String>,
    #[serde(default)]
    pub hidden_app_ids: Vec<String>,
    #[serde(default)]
    pub recent_app_ids: Vec<String>,
    #[serde(default)]
    pub custom_key_profile_by_app_id: BTreeMap<String, String>,
}

/// Tier `H-Profile`: Isolated per-controlled-host entry keyed by `hostUuid`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlledHostEntry {
    pub host_uuid: String,
    pub name: String,
    #[serde(default)]
    pub remark: String,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub pair_state: PairState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_epoch_ms: Option<u64>,
    #[serde(default)]
    pub routing: HostRouting,
    #[serde(default)]
    pub vault_refs: ControlledHostVaultRefs,
    /// Sparse per-host overrides merged on top of `client.defaults` at stream launch.
    /// Any in-stream menu/dock change MUST write ONLY here.
    #[serde(default)]
    pub settings: HostStreamProfile,
    #[serde(default)]
    pub app_catalog_prefs: AppCatalogPrefs,
}

impl ControlledHostEntry {
    pub fn new(host_uuid: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            host_uuid: host_uuid.into(),
            name: name.into(),
            remark: String::new(),
            favorite: false,
            pair_state: PairState::NotPaired,
            last_seen_epoch_ms: None,
            routing: HostRouting::default(),
            vault_refs: ControlledHostVaultRefs::default(),
            settings: HostStreamProfile::default(),
            app_catalog_prefs: AppCatalogPrefs::default(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        self.routing.validate()?;
        self.settings.validate()?;
        Ok(())
    }
}

/// Tier `T-Preset`: Reusable input, shortcut bar, right dock, and virtual controller preset pools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientPresetPools {
    #[serde(default)]
    pub key_mappings: Vec<Value>,
    #[serde(default)]
    pub shortcut_bars: Vec<Value>,
    #[serde(default)]
    pub right_docks: Vec<Value>,
    #[serde(default)]
    pub virtual_controllers: Vec<Value>,
    #[serde(default)]
    pub custom_screen_keys: Vec<Value>,
}

impl ClientPresetPools {
    pub fn validate(&self) -> Result<()> {
        let pools: [(&str, &[Value]); 5] = [
            ("client.presets.keyMappings", &self.key_mappings),
            ("client.presets.shortcutBars", &self.shortcut_bars),
            ("client.presets.rightDocks", &self.right_docks),
            ("client.presets.virtualControllers", &self.virtual_controllers),
            ("client.presets.customScreenKeys", &self.custom_screen_keys),
        ];
        for (name, items) in pools {
            for (idx, item) in items.iter().enumerate() {
                if !item.is_object() {
                    return Err(SettingsError::Validation(format!(
                        "{name}[{idx}] must be a JSON object"
                    )));
                }
            }
        }
        Ok(())
    }
}
