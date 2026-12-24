//! Tier `H-Profile` sparse stream profile types (`HostStreamProfile`).
//!
//! Every field in [`HostStreamProfile`] and its sub-structs is `Option<T>` with
//! `skip_serializing_if = "Option::is_none"` so that `client.hosts[i].settings`
//! stores ONLY the fields explicitly overridden for that controlled host.
//! Unset fields inherit from `client.defaults` and then from schema defaults via
//! the sparse inheritance merge engine (`crate::merge`).

use crate::error::{Result, SettingsError};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionMode {
    #[default]
    Fixed,
    MatchHost,
    MatchClient,
    SmartDisplay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AutoBitrateMode {
    #[default]
    Balanced,
    Quality,
    Stable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VideoFecMode {
    #[default]
    FollowHost,
    Fixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    #[default]
    Auto,
    H264,
    Hevc,
    Av1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HdrMode {
    #[default]
    Hdr10,
    Hlg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ColorRange {
    #[default]
    Auto,
    Limited,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SdrToHdrMode {
    #[default]
    Off,
    Shader,
    Aihdr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FramePacing {
    LowestLatency,
    #[default]
    Balanced,
    CapFps,
    Smoothest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowDisplayMode {
    #[default]
    Fullscreen,
    Borderless,
    Windowed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PreferDisplayMode {
    #[default]
    Physical,
    Virtual,
    SuperScreen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AudioChannels {
    #[default]
    Stereo,
    #[serde(rename = "surround_51")]
    Surround51,
    #[serde(rename = "surround_71")]
    Surround71,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MicrophoneBackend {
    #[default]
    Auto,
    Wasapi,
    Usbip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TouchMode {
    #[default]
    Trackpad,
    DirectTouch,
    AbsoluteMouse,
    Ds5Touchpad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CaptureSystemKeys {
    Never,
    #[default]
    Fullscreen,
    Always,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HostGamepad {
    #[default]
    Auto,
    X360,
    Ds4,
    Ds5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AnalogScrolling {
    Off,
    Left,
    #[default]
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StreamOrientation {
    #[default]
    Auto,
    Landscape,
    Portrait,
}

/// Complete stream, display, audio, input, and preset-binding profile.
/// All fields are optional so it serves both `client.defaults` and sparse `client.hosts[i].settings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostStreamProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<VideoProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_display_and_session: Option<HostDisplayAndSessionProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<InputProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collaboration_and_lifecycle: Option<CollaborationAndLifecycleProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_presets: Option<BoundPresetsProfile>,
}

impl HostStreamProfile {
    /// Returns `true` when no override fields are set.
    pub fn is_empty(&self) -> bool {
        self.video.is_none()
            && self.host_display_and_session.is_none()
            && self.audio.is_none()
            && self.input.is_none()
            && self.collaboration_and_lifecycle.is_none()
            && self.bound_presets.is_none()
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(v) = &self.video {
            v.validate()?;
        }
        if let Some(d) = &self.host_display_and_session {
            d.validate()?;
        }
        if let Some(a) = &self.audio {
            a.validate()?;
        }
        if let Some(i) = &self.input {
            i.validate()?;
        }
        if let Some(c) = &self.collaboration_and_lifecycle {
            c.validate()?;
        }
        Ok(())
    }
}

/// Validate a `<width>x<height>` resolution string (e.g. `"1920x1080"`).
pub(crate) fn validate_resolution_str(field: &str, value: &str) -> Result<()> {
    let Some((w_str, h_str)) = value.split_once('x') else {
        return Err(SettingsError::Validation(format!(
            "{field} '{value}' must be formatted as '<width>x<height>'"
        )));
    };
    if w_str.is_empty()
        || h_str.is_empty()
        || !w_str.bytes().all(|b| b.is_ascii_digit())
        || !h_str.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(SettingsError::Validation(format!(
            "{field} '{value}' must contain positive integer dimensions '<width>x<height>'"
        )));
    }
    let width: u32 = w_str.parse().map_err(|_| {
        SettingsError::Validation(format!("{field} '{value}' width out of range"))
    })?;
    let height: u32 = h_str.parse().map_err(|_| {
        SettingsError::Validation(format!("{field} '{value}' height out of range"))
    })?;
    if !(320..=15_360).contains(&width) || !(240..=15_360).contains(&height) {
        return Err(SettingsError::Validation(format!(
            "{field} '{value}' dimensions out of range (width 320..=15360, height 240..=15360)"
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WanOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
}

impl WanOverride {
    pub fn validate(&self) -> Result<()> {
        if let Some(res) = &self.resolution {
            if !res.is_empty() {
                validate_resolution_str("video.wanOverride.resolution", res)?;
            }
        }
        if let Some(fps) = self.fps {
            if !(10..=480).contains(&fps) {
                return Err(SettingsError::Validation(format!(
                    "video.wanOverride.fps {} out of range 10..=480",
                    fps
                )));
            }
        }
        if let Some(bitrate) = self.bitrate_kbps {
            if !(500..=500_000).contains(&bitrate) {
                return Err(SettingsError::Validation(format!(
                    "video.wanOverride.bitrateKbps {} out of range 500..=500000",
                    bitrate
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SdrToHdrSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<SdrToHdrMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_nits: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saturation: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contrast: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpscaleSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharpness: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_process_dither: Option<bool>,
}

impl UpscaleSettings {
    pub fn validate(&self) -> Result<()> {
        if let Some(sharpness) = self.sharpness {
            if sharpness > 100 {
                return Err(SettingsError::Validation(format!(
                    "video.upscale.sharpness {} out of range 0..=100",
                    sharpness
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VideoProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_mode: Option<ResolutionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_resolutions: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverse_resolution: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotable_screen: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlock_fps: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_bitrate: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_bitrate_mode: Option<AutoBitrateMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_quality_on_loss: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_metered_data: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bandwidth_probe_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metered_bandwidth_probe_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wan_override: Option<WanOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_fec_mode: Option<VideoFecMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_fec_fixed_percentage: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec: Option<VideoCodec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_hdr: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hdr_mode: Option<HdrMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_hdr_high_brightness: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hdr_peak_nits_override: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_yuv444: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_range: Option<ColorRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sdr_to_hdr: Option<SdrToHdrSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upscale: Option<UpscaleSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_vsync: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_pacing: Option<FramePacing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_paced_presentation: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_display_mode: Option<WindowDisplayMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stretch_video: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_position: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_offset_x_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_offset_y_percent: Option<f64>,
}

impl VideoProfile {
    pub fn validate(&self) -> Result<()> {
        if let Some(res) = &self.resolution {
            validate_resolution_str("video.resolution", res)?;
        }
        if let Some(custom) = &self.custom_resolutions {
            for (idx, res) in custom.iter().enumerate() {
                validate_resolution_str(&format!("video.customResolutions[{idx}]"), res)?;
            }
        }
        if let Some(fps) = self.fps {
            if !(10..=480).contains(&fps) {
                return Err(SettingsError::Validation(format!(
                    "video.fps {} out of range 10..=480",
                    fps
                )));
            }
        }
        if let Some(bitrate) = self.bitrate_kbps {
            if !(500..=500_000).contains(&bitrate) {
                return Err(SettingsError::Validation(format!(
                    "video.bitrateKbps {} out of range 500..=500000",
                    bitrate
                )));
            }
        }
        if let Some(fec) = self.video_fec_fixed_percentage {
            if !(1..=255).contains(&fec) {
                return Err(SettingsError::Validation(format!(
                    "video.videoFecFixedPercentage {} out of range 1..=255",
                    fec
                )));
            }
        }
        if let Some(nits) = self.hdr_peak_nits_override {
            if !(100..=10_000).contains(&nits) {
                return Err(SettingsError::Validation(format!(
                    "video.hdrPeakNitsOverride {} out of range 100..=10000",
                    nits
                )));
            }
        }
        if let Some(wan) = &self.wan_override {
            wan.validate()?;
        }
        if let Some(up) = &self.upscale {
            up.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostDisplayAndSessionProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_display_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefer_display_mode: Option<PreferDisplayMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefer_portrait_super_screen: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclusive_display: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_refresh_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_scale_percent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_combination_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gather_windows: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optimize_game_settings_sops: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_screen_off: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_on_disconnect: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_unlock_on_connect: Option<bool>,
}

impl HostDisplayAndSessionProfile {
    pub fn validate(&self) -> Result<()> {
        if let Some(res) = &self.virtual_resolution {
            // Empty string is an explicit merge sentinel meaning "clear inherited virtualResolution".
            if !res.is_empty() {
                validate_resolution_str("hostDisplayAndSession.virtualResolution", res)?;
            }
        }
        if let Some(hz) = self.virtual_refresh_rate {
            if !(1..=480).contains(&hz) {
                return Err(SettingsError::Validation(format!(
                    "hostDisplayAndSession.virtualRefreshRate {} out of range 1..=480",
                    hz
                )));
            }
        }
        if let Some(scale) = self.display_scale_percent {
            if scale != 0 && !(50..=500).contains(&scale) {
                return Err(SettingsError::Validation(format!(
                    "hostDisplayAndSession.displayScalePercent {} must be 0 (host default) or 50..=500",
                    scale
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AudioProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<AudioChannels>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play_audio_on_host: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_mic: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_microphone_on_demand: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microphone_backend: Option<MicrophoneBackend>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mic_bitrate_kbps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_compat_mode: Option<bool>,
}

impl AudioProfile {
    pub fn validate(&self) -> Result<()> {
        if let Some(br) = self.mic_bitrate_kbps {
            if !(16..=256).contains(&br) {
                return Err(SettingsError::Validation(format!(
                    "audio.micBitrateKbps {} out of range 16..=256",
                    br
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GyroAssistSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensitivity: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invert_x: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invert_y: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_key: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InputProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_mouse_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_mouse_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touch_mode: Option<TouchMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touchpad_pointer_speed: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_multi_touch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_local_cursor: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low_latency_touch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub double_tap_drag: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub double_tap_threshold_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub three_finger_ime: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_text_keyboard: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_keyboard_zoom: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mouse_nav_buttons: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_keyboard_esc_passthrough: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_system_keys: Option<CaptureSystemKeys>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_gamepad: Option<HostGamepad>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_dual_sense: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi_controller: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_gamepad: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap_gamepad_face_buttons: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gamepad_deadzone_percent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mouse_emulation: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analog_scrolling: Option<AnalogScrolling>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub osc_right_stick_mouse_look: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gamepad_touchpad_as_mouse: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gamepad_motion_sensors: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gamepad_motion_fallback: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ds5_touchpad_zone_rect: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gyro_assist: Option<GyroAssistSettings>,
}

impl InputProfile {
    pub fn validate(&self) -> Result<()> {
        if let Some(speed) = self.touchpad_pointer_speed {
            if !(25..=400).contains(&speed) {
                return Err(SettingsError::Validation(format!(
                    "input.touchpadPointerSpeed {} out of range 25..=400",
                    speed
                )));
            }
        }
        if let Some(ms) = self.double_tap_threshold_ms {
            if !(50..=500).contains(&ms) {
                return Err(SettingsError::Validation(format!(
                    "input.doubleTapThresholdMs {} out of range 50..=500",
                    ms
                )));
            }
        }
        if let Some(dz) = self.gamepad_deadzone_percent {
            if dz > 20 {
                return Err(SettingsError::Validation(format!(
                    "input.gamepadDeadzonePercent {} out of range 0..=20",
                    dz
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SshProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
}

impl SshProfile {
    pub fn validate(&self) -> Result<()> {
        if let Some(port) = self.port {
            if port == 0 {
                return Err(SettingsError::Validation(
                    "collaborationAndLifecycle.ssh.port must be 1..=65535".into(),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CollaborationAndLifecycleProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_clipboard_text: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_clipboard_image: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_file_drag: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_pip: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_orientation: Option<StreamOrientation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<SshProfile>,
}

impl CollaborationAndLifecycleProfile {
    pub fn validate(&self) -> Result<()> {
        if let Some(ssh) = &self.ssh {
            ssh.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoundPresetsProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_mapping_preset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_bar_preset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_dock_preset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub osc_preset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_onscreen_controls: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_onscreen_keyboard: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_custom_keys: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_virtual_wasd: Option<bool>,
}
