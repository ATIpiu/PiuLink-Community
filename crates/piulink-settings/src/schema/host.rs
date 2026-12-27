//! Host namespace types (`G-Host`, `C-Policy`, host `S-Vault` refs).

use crate::error::{Result, SettingsError};
use crate::schema::client::{
    DEFAULT_COMPANION_PORT, DEFAULT_FILE_TRANSFER_PORT, DEFAULT_HTTP_PORT,
};
use crate::schema::profile::{validate_resolution_str, HostGamepad};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

fn default_true() -> bool {
    true
}

fn default_host_name() -> String {
    "PiuLink Host".to_string()
}

fn default_http_port() -> u16 {
    DEFAULT_HTTP_PORT
}

fn default_companion_port() -> u16 {
    DEFAULT_COMPANION_PORT
}

fn default_file_transfer_port() -> u16 {
    DEFAULT_FILE_TRANSFER_PORT
}

fn default_ssh_port() -> u16 {
    22
}

fn default_fec_percentage() -> u32 {
    20
}

fn default_ping_timeout_ms() -> u32 {
    20_000
}

fn default_system() -> String {
    "system".to_string()
}

fn default_auto_string() -> String {
    "auto".to_string()
}

fn default_dd_revert_delay_ms() -> u32 {
    3000
}

fn default_nvenc_preset() -> u32 {
    1
}

fn default_amd_max_au_size() -> i32 {
    -1
}

fn default_qsv_preset() -> String {
    "medium".to_string()
}

fn default_sw_preset() -> String {
    "11".to_string()
}

fn default_back_button_timeout_ms() -> i32 {
    -1
}

fn default_max_file_size_mb() -> u64 {
    4096
}

fn default_host_tls_key_alias() -> String {
    "piulink.host.tls.v1".to_string()
}

fn default_admin_credential_vault_key() -> String {
    "piulink.host.admin.v1".to_string()
}

fn default_vdisplay_width() -> u32 {
    1920
}

fn default_vdisplay_height() -> u32 {
    1080
}

fn default_vdisplay_fps() -> u32 {
    60
}

fn default_vdisplay_scale_percent() -> u32 {
    100
}

/// Host namespace containing `global`, `clientPolicies`, and `apps`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostNamespace {
    /// Tier `G-Host`: Machine-wide Host configuration.
    #[serde(default)]
    pub global: HostGlobalSettings,
    /// Tier `C-Policy`: Per-controlling-client isolated permissions and remembered display geometry.
    #[serde(default)]
    pub client_policies: Vec<ClientPolicyEntry>,
    /// Unified published application catalog (replaces `apps.json` / `published-apps-v1.json`).
    #[serde(default)]
    pub apps: Vec<Value>,
}

impl HostNamespace {
    pub fn validate(&self) -> Result<()> {
        self.global.validate()?;
        let mut seen = HashSet::with_capacity(self.client_policies.len());
        for policy in &self.client_policies {
            if policy.client_uuid.trim().is_empty() {
                return Err(SettingsError::Validation(
                    "host.clientPolicies[].clientUuid must not be empty".into(),
                ));
            }
            if !seen.insert(policy.client_uuid.as_str()) {
                return Err(SettingsError::Validation(format!(
                    "duplicate clientUuid '{}' in host.clientPolicies",
                    policy.client_uuid
                )));
            }
            policy.validate()?;
        }
        for (idx, app) in self.apps.iter().enumerate() {
            if !app.is_object() {
                return Err(SettingsError::Validation(format!(
                    "host.apps[{idx}] must be a JSON object"
                )));
            }
        }
        Ok(())
    }

    pub fn find_policy(&self, client_uuid: &str) -> Option<&ClientPolicyEntry> {
        self.client_policies
            .iter()
            .find(|p| p.client_uuid == client_uuid)
    }

    pub fn find_policy_mut(&mut self, client_uuid: &str) -> Option<&mut ClientPolicyEntry> {
        self.client_policies
            .iter_mut()
            .find(|p| p.client_uuid == client_uuid)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AddressFamily {
    #[default]
    Ipv4,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LinuxSuiteMode {
    #[default]
    Desktop,
    Niri,
    Headless,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CaptureBackend {
    #[default]
    Auto,
    Wgc,
    Ddx,
    Sck,
    Kms,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DdConfigurationOption {
    #[default]
    Disabled,
    VerifyOnly,
    EnsureActive,
    EnsurePrimary,
    EnsureOnlyDisplay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DdHdrOption {
    #[default]
    Auto,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EncoderBackend {
    #[default]
    Auto,
    Nvenc,
    Amdvce,
    Quicksync,
    Videotoolbox,
    Vaapi,
    Software,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NvencTwopass {
    Disabled,
    #[default]
    QuarterRes,
    FullRes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NvencSplitEncode {
    #[default]
    DriverDecides,
    Enabled,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AmdQuality {
    #[default]
    Balanced,
    Quality,
    Speed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AmdUsage {
    Lowlatency,
    LowlatencyHighQuality,
    Transcoding,
    #[default]
    Ultralowlatency,
    Webcam,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AmdRc {
    #[default]
    Cbr,
    Cqp,
    VbrLatency,
    VbrPeak,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EntropyCoder {
    #[default]
    Auto,
    Cabac,
    Cavlc,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostServiceSettings {
    #[serde(default = "default_true")]
    pub auto_start: bool,
    #[serde(default = "default_true")]
    pub silent_start: bool,
    #[serde(default = "default_true")]
    pub session_guardian: bool,
    #[serde(default)]
    pub auto_unlock_enabled: bool,
    #[serde(default = "default_true")]
    pub recover_windows: bool,
    #[serde(default = "default_system")]
    pub language: String,
    #[serde(default)]
    pub linux_suite_mode: LinuxSuiteMode,
}

impl Default for HostServiceSettings {
    fn default() -> Self {
        Self {
            auto_start: true,
            silent_start: true,
            session_guardian: true,
            auto_unlock_enabled: false,
            recover_windows: true,
            language: default_system(),
            linux_suite_mode: LinuxSuiteMode::Desktop,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostCaptureAndDisplaySettings {
    #[serde(default)]
    pub capture_backend: CaptureBackend,
    #[serde(default)]
    pub adapter_name: Option<String>,
    #[serde(default)]
    pub output_name: Option<String>,
    #[serde(default = "default_true")]
    pub smart_display: bool,
    #[serde(default)]
    pub static_low_hz: bool,
    #[serde(default = "default_true")]
    pub virtual_displays_enabled: bool,
    #[serde(default = "default_true")]
    pub super_screen_isolate: bool,
    #[serde(default)]
    pub dd_configuration_option: DdConfigurationOption,
    #[serde(default = "default_auto_string")]
    pub dd_resolution_option: String,
    #[serde(default = "default_auto_string")]
    pub dd_refresh_rate_option: String,
    #[serde(default)]
    pub dd_hdr_option: DdHdrOption,
    #[serde(default = "default_dd_revert_delay_ms")]
    pub dd_config_revert_delay_ms: u32,
    #[serde(default = "default_true")]
    pub dd_config_revert_on_disconnect: bool,
    #[serde(default)]
    pub vdd_preset_resolutions: Vec<String>,
    #[serde(default)]
    pub vdd_custom_edid: bool,
}

impl Default for HostCaptureAndDisplaySettings {
    fn default() -> Self {
        Self {
            capture_backend: CaptureBackend::Auto,
            adapter_name: None,
            output_name: None,
            smart_display: true,
            static_low_hz: false,
            virtual_displays_enabled: true,
            super_screen_isolate: true,
            dd_configuration_option: DdConfigurationOption::Disabled,
            dd_resolution_option: default_auto_string(),
            dd_refresh_rate_option: default_auto_string(),
            dd_hdr_option: DdHdrOption::Auto,
            dd_config_revert_delay_ms: 3000,
            dd_config_revert_on_disconnect: true,
            vdd_preset_resolutions: Vec::new(),
            vdd_custom_edid: false,
        }
    }
}

impl HostCaptureAndDisplaySettings {
    pub fn validate(&self) -> Result<()> {
        for (idx, res) in self.vdd_preset_resolutions.iter().enumerate() {
            validate_resolution_str(
                &format!("host.global.captureAndDisplay.vddPresetResolutions[{idx}]"),
                res,
            )?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostEncoderSettings {
    #[serde(default)]
    pub backend: EncoderBackend,
    #[serde(default)]
    pub hevc_mode: u32,
    #[serde(default)]
    pub av1_mode: u32,
    #[serde(default = "default_nvenc_preset")]
    pub nvenc_preset: u32,
    #[serde(default)]
    pub nvenc_twopass: NvencTwopass,
    #[serde(default)]
    pub nvenc_split_encode: NvencSplitEncode,
    #[serde(default)]
    pub nvenc_realtime_hags: bool,
    #[serde(default = "default_true")]
    pub nvenc_latency_over_power: bool,
    #[serde(default = "default_true")]
    pub nvenc_open_gl_vulkan_on_dxgi: bool,
    #[serde(default)]
    pub amd_quality: AmdQuality,
    #[serde(default)]
    pub amd_usage: AmdUsage,
    #[serde(default)]
    pub amd_rc: AmdRc,
    #[serde(default)]
    pub amd_coder: EntropyCoder,
    #[serde(default)]
    pub amd_preanalysis: bool,
    #[serde(default = "default_true")]
    pub amd_vbaq: bool,
    #[serde(default)]
    pub amd_enforce_hrd: bool,
    #[serde(default = "default_amd_max_au_size")]
    pub amd_max_au_size: i32,
    #[serde(default = "default_qsv_preset")]
    pub qsv_preset: String,
    #[serde(default)]
    pub qsv_coder: EntropyCoder,
    #[serde(default)]
    pub qsv_low_power: bool,
    #[serde(default = "default_sw_preset")]
    pub sw_preset: String,
}

impl Default for HostEncoderSettings {
    fn default() -> Self {
        Self {
            backend: EncoderBackend::Auto,
            hevc_mode: 0,
            av1_mode: 0,
            nvenc_preset: 1,
            nvenc_twopass: NvencTwopass::QuarterRes,
            nvenc_split_encode: NvencSplitEncode::DriverDecides,
            nvenc_realtime_hags: false,
            nvenc_latency_over_power: true,
            nvenc_open_gl_vulkan_on_dxgi: true,
            amd_quality: AmdQuality::Balanced,
            amd_usage: AmdUsage::Ultralowlatency,
            amd_rc: AmdRc::Cbr,
            amd_coder: EntropyCoder::Auto,
            amd_preanalysis: false,
            amd_vbaq: true,
            amd_enforce_hrd: false,
            amd_max_au_size: -1,
            qsv_preset: default_qsv_preset(),
            qsv_coder: EntropyCoder::Auto,
            qsv_low_power: false,
            sw_preset: default_sw_preset(),
        }
    }
}

impl HostEncoderSettings {
    pub fn validate(&self) -> Result<()> {
        if self.hevc_mode > 3 {
            return Err(SettingsError::Validation(format!(
                "host.global.encoder.hevcMode {} out of range 0..=3",
                self.hevc_mode
            )));
        }
        if self.av1_mode > 3 {
            return Err(SettingsError::Validation(format!(
                "host.global.encoder.av1Mode {} out of range 0..=3",
                self.av1_mode
            )));
        }
        if !(1..=7).contains(&self.nvenc_preset) {
            return Err(SettingsError::Validation(format!(
                "host.global.encoder.nvencPreset {} out of range 1..=7",
                self.nvenc_preset
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostAudioSettings {
    #[serde(default = "default_true")]
    pub stream_audio: bool,
    #[serde(default)]
    pub audio_sink: Option<String>,
    #[serde(default)]
    pub virtual_sink: Option<String>,
    #[serde(default = "default_true")]
    pub install_steam_audio_drivers: bool,
    #[serde(default)]
    pub microphone_device: Option<String>,
    #[serde(default)]
    pub microphone_default_input: bool,
}

impl Default for HostAudioSettings {
    fn default() -> Self {
        Self {
            stream_audio: true,
            audio_sink: None,
            virtual_sink: None,
            install_steam_audio_drivers: true,
            microphone_device: None,
            microphone_default_input: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostInputSettings {
    #[serde(default = "default_true")]
    pub mouse: bool,
    #[serde(default = "default_true")]
    pub keyboard: bool,
    #[serde(default = "default_true")]
    pub high_resolution_scrolling: bool,
    #[serde(default = "default_true")]
    pub native_pen_touch: bool,
    #[serde(default = "default_true")]
    pub always_send_scancodes: bool,
    #[serde(default)]
    pub key_right_alt_to_key_win: bool,
    #[serde(default)]
    pub key_repeat_delay_ms: Option<u32>,
    #[serde(default)]
    pub key_repeat_frequency_hz: Option<f64>,
    #[serde(default)]
    pub keybindings: Vec<i32>,
    #[serde(default = "default_true")]
    pub controller: bool,
    #[serde(default = "default_true")]
    pub client_gamepad_override: bool,
    #[serde(default)]
    pub default_gamepad_type: HostGamepad,
    #[serde(default = "default_true")]
    pub motion_as_ds4: bool,
    #[serde(default = "default_true")]
    pub touchpad_as_ds4: bool,
    #[serde(default = "default_true")]
    pub ds4_back_as_touchpad_click: bool,
    #[serde(default = "default_back_button_timeout_ms")]
    pub back_button_timeout_ms: i32,
}

impl Default for HostInputSettings {
    fn default() -> Self {
        Self {
            mouse: true,
            keyboard: true,
            high_resolution_scrolling: true,
            native_pen_touch: true,
            always_send_scancodes: true,
            key_right_alt_to_key_win: false,
            key_repeat_delay_ms: None,
            key_repeat_frequency_hz: None,
            keybindings: Vec::new(),
            controller: true,
            client_gamepad_override: true,
            default_gamepad_type: HostGamepad::Auto,
            motion_as_ds4: true,
            touchpad_as_ds4: true,
            ds4_back_as_touchpad_click: true,
            back_button_timeout_ms: -1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostFileTransferSettings {
    #[serde(default)]
    pub inbox_dir: String,
    #[serde(default = "default_max_file_size_mb")]
    pub max_file_size_mb: u64,
}

impl Default for HostFileTransferSettings {
    fn default() -> Self {
        Self {
            inbox_dir: String::new(),
            max_file_size_mb: 4096,
        }
    }
}

impl HostFileTransferSettings {
    pub fn validate(&self) -> Result<()> {
        if self.max_file_size_mb < 1 {
            return Err(SettingsError::Validation(
                "host.global.fileTransfer.maxFileSizeMb must be >= 1".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostVaultRefs {
    #[serde(default)]
    pub host_identity_id: String,
    #[serde(default = "default_host_tls_key_alias")]
    pub host_tls_key_alias: String,
    #[serde(default)]
    pub access_password_configured: bool,
    #[serde(default)]
    pub invite_owner_token_vault_key: Option<String>,
    #[serde(default = "default_admin_credential_vault_key")]
    pub admin_credential_vault_key: String,
}

impl Default for HostVaultRefs {
    fn default() -> Self {
        Self {
            host_identity_id: String::new(),
            host_tls_key_alias: default_host_tls_key_alias(),
            access_password_configured: false,
            invite_owner_token_vault_key: None,
            admin_credential_vault_key: default_admin_credential_vault_key(),
        }
    }
}

/// Tier `G-Host`: Machine-wide Host configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostGlobalSettings {
    #[serde(default = "default_host_name")]
    pub host_name: String,
    #[serde(default = "default_http_port")]
    pub http_port: u16,
    #[serde(default = "default_companion_port")]
    pub companion_port: u16,
    #[serde(default = "default_file_transfer_port")]
    pub file_transfer_port: u16,
    #[serde(default = "default_ssh_port")]
    pub ssh_port: u16,
    #[serde(default)]
    pub address_family: AddressFamily,
    #[serde(default)]
    pub bind_address: Option<String>,
    #[serde(default)]
    pub upnp: bool,
    #[serde(default = "default_fec_percentage")]
    pub fec_percentage: u32,
    #[serde(default = "default_ping_timeout_ms")]
    pub ping_timeout_ms: u32,
    #[serde(default = "default_true")]
    pub public_direct_enabled: bool,
    #[serde(default = "default_true")]
    pub invite_enabled: bool,
    #[serde(default)]
    pub rendezvous_servers: Vec<String>,
    #[serde(default)]
    pub service: HostServiceSettings,
    #[serde(default)]
    pub capture_and_display: HostCaptureAndDisplaySettings,
    #[serde(default)]
    pub encoder: HostEncoderSettings,
    #[serde(default)]
    pub audio: HostAudioSettings,
    #[serde(default)]
    pub input: HostInputSettings,
    #[serde(default)]
    pub file_transfer: HostFileTransferSettings,
    #[serde(default)]
    pub vault_refs: HostVaultRefs,
}

impl Default for HostGlobalSettings {
    fn default() -> Self {
        Self {
            host_name: default_host_name(),
            http_port: DEFAULT_HTTP_PORT,
            companion_port: DEFAULT_COMPANION_PORT,
            file_transfer_port: DEFAULT_FILE_TRANSFER_PORT,
            ssh_port: 22,
            address_family: AddressFamily::Ipv4,
            bind_address: None,
            upnp: false,
            fec_percentage: 20,
            ping_timeout_ms: 20_000,
            public_direct_enabled: true,
            invite_enabled: true,
            rendezvous_servers: Vec::new(),
            service: HostServiceSettings::default(),
            capture_and_display: HostCaptureAndDisplaySettings::default(),
            encoder: HostEncoderSettings::default(),
            audio: HostAudioSettings::default(),
            input: HostInputSettings::default(),
            file_transfer: HostFileTransferSettings::default(),
            vault_refs: HostVaultRefs::default(),
        }
    }
}

impl HostGlobalSettings {
    pub fn validate(&self) -> Result<()> {
        if !(1024..=65514).contains(&self.http_port) {
            return Err(SettingsError::Validation(format!(
                "host.global.httpPort {} out of range 1024..=65514",
                self.http_port
            )));
        }
        if !(1..=255).contains(&self.fec_percentage) {
            return Err(SettingsError::Validation(format!(
                "host.global.fecPercentage {} out of range 1..=255",
                self.fec_percentage
            )));
        }
        if !(1000..=300_000).contains(&self.ping_timeout_ms) {
            return Err(SettingsError::Validation(format!(
                "host.global.pingTimeoutMs {} out of range 1000..=300000",
                self.ping_timeout_ms
            )));
        }
        self.capture_and_display.validate()?;
        self.encoder.validate()?;
        self.file_transfer.validate()?;
        Ok(())
    }
}

/// Per-controlling-client fine-grained permissions (`host.clientPolicies[i].permissions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientPermissions {
    #[serde(default = "default_true")]
    pub allow_input: bool,
    #[serde(default = "default_true")]
    pub allow_display_topology_change: bool,
    #[serde(default = "default_true")]
    pub allow_audio_mute_and_mic: bool,
    #[serde(default = "default_true")]
    pub allow_clipboard: bool,
    #[serde(default = "default_true")]
    pub allow_file_transfer: bool,
    #[serde(default)]
    pub allow_ssh_terminal: bool,
    #[serde(default = "default_true")]
    pub allow_auto_unlock: bool,
}

impl Default for ClientPermissions {
    fn default() -> Self {
        Self {
            allow_input: true,
            allow_display_topology_change: true,
            allow_audio_mute_and_mic: true,
            allow_clipboard: true,
            allow_file_transfer: true,
            allow_ssh_terminal: false,
            allow_auto_unlock: true,
        }
    }
}

/// Remembered virtual display geometry for a specific controlling client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RememberedVirtualDisplay {
    #[serde(default = "default_vdisplay_width")]
    pub width: u32,
    #[serde(default = "default_vdisplay_height")]
    pub height: u32,
    #[serde(default = "default_vdisplay_fps")]
    pub fps: u32,
    #[serde(default = "default_vdisplay_scale_percent")]
    pub scale_percent: u32,
    #[serde(default)]
    pub prefer_super_screen: bool,
}

impl Default for RememberedVirtualDisplay {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 60,
            scale_percent: 100,
            prefer_super_screen: false,
        }
    }
}

impl RememberedVirtualDisplay {
    pub fn validate(&self) -> Result<()> {
        if !(320..=15_360).contains(&self.width) {
            return Err(SettingsError::Validation(format!(
                "rememberedVirtualDisplay.width {} out of range 320..=15360",
                self.width
            )));
        }
        if !(240..=15_360).contains(&self.height) {
            return Err(SettingsError::Validation(format!(
                "rememberedVirtualDisplay.height {} out of range 240..=15360",
                self.height
            )));
        }
        if !(1..=480).contains(&self.fps) {
            return Err(SettingsError::Validation(format!(
                "rememberedVirtualDisplay.fps {} out of range 1..=480",
                self.fps
            )));
        }
        if !(50..=500).contains(&self.scale_percent) {
            return Err(SettingsError::Validation(format!(
                "rememberedVirtualDisplay.scalePercent {} out of range 50..=500",
                self.scale_percent
            )));
        }
        Ok(())
    }
}

/// Tier `C-Policy`: Per-controlling-client isolated permissions and remembered display geometry on this Host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientPolicyEntry {
    pub client_uuid: String,
    pub cert_fingerprint: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub trusted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected: Option<String>,
    #[serde(default)]
    pub permissions: ClientPermissions,
    #[serde(default)]
    pub remembered_virtual_display: RememberedVirtualDisplay,
}

impl ClientPolicyEntry {
    pub fn validate(&self) -> Result<()> {
        self.remembered_virtual_display.validate()?;
        Ok(())
    }
}
