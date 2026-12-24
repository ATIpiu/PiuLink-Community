//! Sparse inheritance merge engine for `H-Profile` settings.
//!
//! Computes the deterministic effective launch profile:
//! `EffectiveProfile = SchemaDefaults ⊕ client.defaults ⊕ client.hosts[hostUuid].settings ⊕ WanOverride(if route ∈ {Wan, P2p})`

use crate::error::{Result, SettingsError};
use crate::schema::*;
use serde::{Deserialize, Serialize};

/// Active network route classification used to determine whether `video.wanOverride` applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkRouteKind {
    Lan,
    Wan,
    P2p,
    Manual,
    Ipv6,
    Auto,
}

impl NetworkRouteKind {
    /// Returns `true` for routes that should trigger `video.wanOverride` when enabled.
    pub fn is_wan_like(self) -> bool {
        matches!(self, Self::Wan | Self::P2p)
    }
}

/// Fully resolved, non-optional effective stream profile produced by the merge engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveHostStreamProfile {
    pub video: EffectiveVideoProfile,
    pub host_display_and_session: EffectiveHostDisplayAndSessionProfile,
    pub audio: EffectiveAudioProfile,
    pub input: EffectiveInputProfile,
    pub collaboration_and_lifecycle: EffectiveCollaborationAndLifecycleProfile,
    pub bound_presets: EffectiveBoundPresetsProfile,
}

impl Default for EffectiveHostStreamProfile {
    fn default() -> Self {
        Self {
            video: EffectiveVideoProfile::default(),
            host_display_and_session: EffectiveHostDisplayAndSessionProfile::default(),
            audio: EffectiveAudioProfile::default(),
            input: EffectiveInputProfile::default(),
            collaboration_and_lifecycle: EffectiveCollaborationAndLifecycleProfile::default(),
            bound_presets: EffectiveBoundPresetsProfile::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveWanOverride {
    pub enabled: bool,
    pub resolution: Option<String>,
    pub fps: Option<u32>,
    pub bitrate_kbps: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveSdrToHdrSettings {
    pub mode: SdrToHdrMode,
    pub peak_nits: u32,
    pub saturation: u32,
    pub contrast: u32,
}

impl Default for EffectiveSdrToHdrSettings {
    fn default() -> Self {
        Self {
            mode: SdrToHdrMode::Off,
            peak_nits: 500,
            saturation: 130,
            contrast: 100,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveUpscaleSettings {
    pub mode: i32,
    pub sharpness: u32,
    pub post_process_dither: bool,
}

impl Default for EffectiveUpscaleSettings {
    fn default() -> Self {
        Self {
            mode: 0,
            sharpness: 50,
            post_process_dither: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveVideoProfile {
    pub resolution: String,
    pub resolution_mode: ResolutionMode,
    pub custom_resolutions: Vec<String>,
    pub reverse_resolution: bool,
    pub rotable_screen: bool,
    pub fps: u32,
    pub unlock_fps: bool,
    pub bitrate_kbps: u32,
    pub auto_bitrate: bool,
    pub auto_bitrate_mode: AutoBitrateMode,
    pub hold_quality_on_loss: bool,
    pub save_metered_data: bool,
    pub bandwidth_probe_enabled: bool,
    pub metered_bandwidth_probe_enabled: bool,
    pub wan_override: EffectiveWanOverride,
    pub video_fec_mode: VideoFecMode,
    pub video_fec_fixed_percentage: u32,
    pub codec: VideoCodec,
    pub enable_hdr: bool,
    pub hdr_mode: HdrMode,
    pub enable_hdr_high_brightness: bool,
    pub hdr_peak_nits_override: Option<u32>,
    pub enable_yuv444: bool,
    pub color_range: ColorRange,
    pub sdr_to_hdr: EffectiveSdrToHdrSettings,
    pub upscale: EffectiveUpscaleSettings,
    pub enable_vsync: bool,
    pub frame_pacing: FramePacing,
    pub host_paced_presentation: bool,
    pub window_display_mode: WindowDisplayMode,
    pub stretch_video: bool,
    pub screen_position: String,
    pub screen_offset_x_percent: f64,
    pub screen_offset_y_percent: f64,
}

impl Default for EffectiveVideoProfile {
    fn default() -> Self {
        Self {
            resolution: "1920x1080".to_string(),
            resolution_mode: ResolutionMode::Fixed,
            custom_resolutions: Vec::new(),
            reverse_resolution: false,
            rotable_screen: false,
            fps: 60,
            unlock_fps: false,
            bitrate_kbps: 20_000,
            auto_bitrate: true,
            auto_bitrate_mode: AutoBitrateMode::Balanced,
            hold_quality_on_loss: true,
            save_metered_data: false,
            bandwidth_probe_enabled: false,
            metered_bandwidth_probe_enabled: false,
            wan_override: EffectiveWanOverride::default(),
            video_fec_mode: VideoFecMode::FollowHost,
            video_fec_fixed_percentage: 20,
            codec: VideoCodec::Auto,
            enable_hdr: false,
            hdr_mode: HdrMode::Hdr10,
            enable_hdr_high_brightness: false,
            hdr_peak_nits_override: None,
            enable_yuv444: false,
            color_range: ColorRange::Auto,
            sdr_to_hdr: EffectiveSdrToHdrSettings::default(),
            upscale: EffectiveUpscaleSettings::default(),
            enable_vsync: false,
            frame_pacing: FramePacing::Balanced,
            host_paced_presentation: true,
            window_display_mode: WindowDisplayMode::Fullscreen,
            stretch_video: false,
            screen_position: "center".to_string(),
            screen_offset_x_percent: 0.0,
            screen_offset_y_percent: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveHostDisplayAndSessionProfile {
    pub target_display_id: Option<String>,
    pub prefer_display_mode: PreferDisplayMode,
    pub prefer_portrait_super_screen: bool,
    pub exclusive_display: bool,
    pub virtual_resolution: Option<String>,
    pub virtual_refresh_rate: Option<u32>,
    pub display_scale_percent: u32,
    pub screen_combination_mode: String,
    pub gather_windows: bool,
    pub optimize_game_settings_sops: bool,
    pub privacy_screen_off: bool,
    pub lock_on_disconnect: bool,
    pub auto_unlock_on_connect: bool,
}

impl Default for EffectiveHostDisplayAndSessionProfile {
    fn default() -> Self {
        Self {
            target_display_id: None,
            prefer_display_mode: PreferDisplayMode::Physical,
            prefer_portrait_super_screen: false,
            exclusive_display: false,
            virtual_resolution: None,
            virtual_refresh_rate: None,
            display_scale_percent: 0,
            screen_combination_mode: "host_default".to_string(),
            gather_windows: false,
            optimize_game_settings_sops: true,
            privacy_screen_off: false,
            lock_on_disconnect: false,
            auto_unlock_on_connect: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveAudioProfile {
    pub channels: AudioChannels,
    pub play_audio_on_host: bool,
    pub control_only: bool,
    pub enable_mic: bool,
    pub auto_microphone_on_demand: bool,
    pub microphone_backend: MicrophoneBackend,
    pub mic_bitrate_kbps: u32,
    pub audio_compat_mode: bool,
}

impl Default for EffectiveAudioProfile {
    fn default() -> Self {
        Self {
            channels: AudioChannels::Stereo,
            play_audio_on_host: false,
            control_only: false,
            enable_mic: false,
            auto_microphone_on_demand: false,
            microphone_backend: MicrophoneBackend::Auto,
            mic_bitrate_kbps: 64,
            audio_compat_mode: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveGyroAssistSettings {
    pub enabled: bool,
    pub sensitivity: f64,
    pub invert_x: bool,
    pub invert_y: bool,
    pub activation_key: i32,
}

impl Default for EffectiveGyroAssistSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            sensitivity: 1.0,
            invert_x: false,
            invert_y: false,
            activation_key: -1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveInputProfile {
    pub desktop_mouse_mode: bool,
    pub game_mouse_mode: bool,
    pub touch_mode: TouchMode,
    pub touchpad_pointer_speed: u32,
    pub native_multi_touch: bool,
    pub show_local_cursor: bool,
    pub low_latency_touch: bool,
    pub double_tap_drag: bool,
    pub double_tap_threshold_ms: u32,
    pub three_finger_ime: bool,
    pub auto_text_keyboard: bool,
    pub keep_keyboard_zoom: bool,
    pub mouse_nav_buttons: bool,
    pub external_keyboard_esc_passthrough: bool,
    pub capture_system_keys: CaptureSystemKeys,
    pub host_gamepad: HostGamepad,
    pub native_dual_sense: bool,
    pub multi_controller: bool,
    pub background_gamepad: bool,
    pub swap_gamepad_face_buttons: bool,
    pub gamepad_deadzone_percent: u32,
    pub mouse_emulation: bool,
    pub analog_scrolling: AnalogScrolling,
    pub osc_right_stick_mouse_look: bool,
    pub gamepad_touchpad_as_mouse: bool,
    pub gamepad_motion_sensors: bool,
    pub gamepad_motion_fallback: bool,
    pub ds5_touchpad_zone_rect: String,
    pub gyro_assist: EffectiveGyroAssistSettings,
}

impl Default for EffectiveInputProfile {
    fn default() -> Self {
        Self {
            desktop_mouse_mode: true,
            game_mouse_mode: false,
            touch_mode: TouchMode::Trackpad,
            touchpad_pointer_speed: 100,
            native_multi_touch: false,
            show_local_cursor: false,
            low_latency_touch: false,
            double_tap_drag: false,
            double_tap_threshold_ms: 125,
            three_finger_ime: true,
            auto_text_keyboard: true,
            keep_keyboard_zoom: false,
            mouse_nav_buttons: false,
            external_keyboard_esc_passthrough: true,
            capture_system_keys: CaptureSystemKeys::Fullscreen,
            host_gamepad: HostGamepad::Auto,
            native_dual_sense: false,
            multi_controller: true,
            background_gamepad: false,
            swap_gamepad_face_buttons: false,
            gamepad_deadzone_percent: 7,
            mouse_emulation: true,
            analog_scrolling: AnalogScrolling::Right,
            osc_right_stick_mouse_look: false,
            gamepad_touchpad_as_mouse: false,
            gamepad_motion_sensors: true,
            gamepad_motion_fallback: false,
            ds5_touchpad_zone_rect: String::new(),
            gyro_assist: EffectiveGyroAssistSettings::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveSshProfile {
    pub host: Option<String>,
    pub port: u16,
    pub user: Option<String>,
    pub platform: Option<String>,
}

impl Default for EffectiveSshProfile {
    fn default() -> Self {
        Self {
            host: None,
            port: 22,
            user: None,
            platform: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveCollaborationAndLifecycleProfile {
    pub share_clipboard_text: bool,
    pub share_clipboard_image: bool,
    pub virtual_file_drag: bool,
    pub enable_pip: bool,
    pub stream_orientation: StreamOrientation,
    pub ssh: EffectiveSshProfile,
}

impl Default for EffectiveCollaborationAndLifecycleProfile {
    fn default() -> Self {
        Self {
            share_clipboard_text: true,
            share_clipboard_image: false,
            virtual_file_drag: true,
            enable_pip: true,
            stream_orientation: StreamOrientation::Auto,
            ssh: EffectiveSshProfile::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveBoundPresetsProfile {
    pub key_mapping_preset_id: String,
    pub shortcut_bar_preset_id: String,
    pub right_dock_preset_id: String,
    pub osc_preset_id: String,
    pub show_onscreen_controls: bool,
    pub show_onscreen_keyboard: bool,
    pub show_custom_keys: bool,
    pub show_virtual_wasd: bool,
}

impl Default for EffectiveBoundPresetsProfile {
    fn default() -> Self {
        Self {
            key_mapping_preset_id: "default".to_string(),
            shortcut_bar_preset_id: "default".to_string(),
            right_dock_preset_id: "default".to_string(),
            osc_preset_id: "default".to_string(),
            show_onscreen_controls: false,
            show_onscreen_keyboard: false,
            show_custom_keys: false,
            show_virtual_wasd: false,
        }
    }
}

/// Merge an optional string field from a sparse layer into an effective `Option<String>`.
///
/// - `None`: inherit the lower layer's value unchanged.
/// - `Some("")`: explicitly clear any inherited value back to `None`.
/// - `Some(non_empty)`: override with `Some(non_empty)`.
fn apply_optional_string(target: &mut Option<String>, src: &Option<String>) {
    if let Some(v) = src {
        if v.is_empty() {
            *target = None;
        } else {
            *target = Some(v.clone());
        }
    }
}

/// Apply a sparse [`HostStreamProfile`] layer onto an [`EffectiveHostStreamProfile`].
pub fn apply_profile_layer(target: &mut EffectiveHostStreamProfile, layer: &HostStreamProfile) {
    if let Some(v) = &layer.video {
        apply_video_layer(&mut target.video, v);
    }
    if let Some(d) = &layer.host_display_and_session {
        apply_display_layer(&mut target.host_display_and_session, d);
    }
    if let Some(a) = &layer.audio {
        apply_audio_layer(&mut target.audio, a);
    }
    if let Some(i) = &layer.input {
        apply_input_layer(&mut target.input, i);
    }
    if let Some(c) = &layer.collaboration_and_lifecycle {
        apply_collab_layer(&mut target.collaboration_and_lifecycle, c);
    }
    if let Some(p) = &layer.bound_presets {
        apply_presets_layer(&mut target.bound_presets, p);
    }
}

fn apply_video_layer(t: &mut EffectiveVideoProfile, s: &VideoProfile) {
    if let Some(v) = &s.resolution {
        t.resolution = v.clone();
    }
    if let Some(v) = s.resolution_mode {
        t.resolution_mode = v;
    }
    if let Some(v) = &s.custom_resolutions {
        t.custom_resolutions = v.clone();
    }
    if let Some(v) = s.reverse_resolution {
        t.reverse_resolution = v;
    }
    if let Some(v) = s.rotable_screen {
        t.rotable_screen = v;
    }
    if let Some(v) = s.fps {
        t.fps = v;
    }
    if let Some(v) = s.unlock_fps {
        t.unlock_fps = v;
    }
    if let Some(v) = s.bitrate_kbps {
        t.bitrate_kbps = v;
    }
    if let Some(v) = s.auto_bitrate {
        t.auto_bitrate = v;
    }
    if let Some(v) = s.auto_bitrate_mode {
        t.auto_bitrate_mode = v;
    }
    if let Some(v) = s.hold_quality_on_loss {
        t.hold_quality_on_loss = v;
    }
    if let Some(v) = s.save_metered_data {
        t.save_metered_data = v;
    }
    if let Some(v) = s.bandwidth_probe_enabled {
        t.bandwidth_probe_enabled = v;
    }
    if let Some(v) = s.metered_bandwidth_probe_enabled {
        t.metered_bandwidth_probe_enabled = v;
    }
    if let Some(w) = &s.wan_override {
        if let Some(v) = w.enabled {
            t.wan_override.enabled = v;
        }
        apply_optional_string(&mut t.wan_override.resolution, &w.resolution);
        if let Some(v) = w.fps {
            t.wan_override.fps = Some(v);
        }
        if let Some(v) = w.bitrate_kbps {
            t.wan_override.bitrate_kbps = Some(v);
        }
    }
    if let Some(v) = s.video_fec_mode {
        t.video_fec_mode = v;
    }
    if let Some(v) = s.video_fec_fixed_percentage {
        t.video_fec_fixed_percentage = v;
    }
    if let Some(v) = s.codec {
        t.codec = v;
    }
    if let Some(v) = s.enable_hdr {
        t.enable_hdr = v;
    }
    if let Some(v) = s.hdr_mode {
        t.hdr_mode = v;
    }
    if let Some(v) = s.enable_hdr_high_brightness {
        t.enable_hdr_high_brightness = v;
    }
    if let Some(v) = s.hdr_peak_nits_override {
        t.hdr_peak_nits_override = Some(v);
    }
    if let Some(v) = s.enable_yuv444 {
        t.enable_yuv444 = v;
    }
    if let Some(v) = s.color_range {
        t.color_range = v;
    }
    if let Some(hdr) = &s.sdr_to_hdr {
        if let Some(v) = hdr.mode {
            t.sdr_to_hdr.mode = v;
        }
        if let Some(v) = hdr.peak_nits {
            t.sdr_to_hdr.peak_nits = v;
        }
        if let Some(v) = hdr.saturation {
            t.sdr_to_hdr.saturation = v;
        }
        if let Some(v) = hdr.contrast {
            t.sdr_to_hdr.contrast = v;
        }
    }
    if let Some(up) = &s.upscale {
        if let Some(v) = up.mode {
            t.upscale.mode = v;
        }
        if let Some(v) = up.sharpness {
            t.upscale.sharpness = v;
        }
        if let Some(v) = up.post_process_dither {
            t.upscale.post_process_dither = v;
        }
    }
    if let Some(v) = s.enable_vsync {
        t.enable_vsync = v;
    }
    if let Some(v) = s.frame_pacing {
        t.frame_pacing = v;
    }
    if let Some(v) = s.host_paced_presentation {
        t.host_paced_presentation = v;
    }
    if let Some(v) = s.window_display_mode {
        t.window_display_mode = v;
    }
    if let Some(v) = s.stretch_video {
        t.stretch_video = v;
    }
    if let Some(v) = &s.screen_position {
        t.screen_position = v.clone();
    }
    if let Some(v) = s.screen_offset_x_percent {
        t.screen_offset_x_percent = v;
    }
    if let Some(v) = s.screen_offset_y_percent {
        t.screen_offset_y_percent = v;
    }
}

fn apply_display_layer(
    t: &mut EffectiveHostDisplayAndSessionProfile,
    s: &HostDisplayAndSessionProfile,
) {
    apply_optional_string(&mut t.target_display_id, &s.target_display_id);
    if let Some(v) = s.prefer_display_mode {
        t.prefer_display_mode = v;
    }
    if let Some(v) = s.prefer_portrait_super_screen {
        t.prefer_portrait_super_screen = v;
    }
    if let Some(v) = s.exclusive_display {
        t.exclusive_display = v;
    }
    apply_optional_string(&mut t.virtual_resolution, &s.virtual_resolution);
    if let Some(v) = s.virtual_refresh_rate {
        t.virtual_refresh_rate = Some(v);
    }
    if let Some(v) = s.display_scale_percent {
        t.display_scale_percent = v;
    }
    if let Some(v) = &s.screen_combination_mode {
        t.screen_combination_mode = v.clone();
    }
    if let Some(v) = s.gather_windows {
        t.gather_windows = v;
    }
    if let Some(v) = s.optimize_game_settings_sops {
        t.optimize_game_settings_sops = v;
    }
    if let Some(v) = s.privacy_screen_off {
        t.privacy_screen_off = v;
    }
    if let Some(v) = s.lock_on_disconnect {
        t.lock_on_disconnect = v;
    }
    if let Some(v) = s.auto_unlock_on_connect {
        t.auto_unlock_on_connect = v;
    }
}

fn apply_audio_layer(t: &mut EffectiveAudioProfile, s: &AudioProfile) {
    if let Some(v) = s.channels {
        t.channels = v;
    }
    if let Some(v) = s.play_audio_on_host {
        t.play_audio_on_host = v;
    }
    if let Some(v) = s.control_only {
        t.control_only = v;
    }
    if let Some(v) = s.enable_mic {
        t.enable_mic = v;
    }
    if let Some(v) = s.auto_microphone_on_demand {
        t.auto_microphone_on_demand = v;
    }
    if let Some(v) = s.microphone_backend {
        t.microphone_backend = v;
    }
    if let Some(v) = s.mic_bitrate_kbps {
        t.mic_bitrate_kbps = v;
    }
    if let Some(v) = s.audio_compat_mode {
        t.audio_compat_mode = v;
    }
}

fn apply_input_layer(t: &mut EffectiveInputProfile, s: &InputProfile) {
    if let Some(v) = s.desktop_mouse_mode {
        t.desktop_mouse_mode = v;
    }
    if let Some(v) = s.game_mouse_mode {
        t.game_mouse_mode = v;
    }
    if let Some(v) = s.touch_mode {
        t.touch_mode = v;
    }
    if let Some(v) = s.touchpad_pointer_speed {
        t.touchpad_pointer_speed = v;
    }
    if let Some(v) = s.native_multi_touch {
        t.native_multi_touch = v;
    }
    if let Some(v) = s.show_local_cursor {
        t.show_local_cursor = v;
    }
    if let Some(v) = s.low_latency_touch {
        t.low_latency_touch = v;
    }
    if let Some(v) = s.double_tap_drag {
        t.double_tap_drag = v;
    }
    if let Some(v) = s.double_tap_threshold_ms {
        t.double_tap_threshold_ms = v;
    }
    if let Some(v) = s.three_finger_ime {
        t.three_finger_ime = v;
    }
    if let Some(v) = s.auto_text_keyboard {
        t.auto_text_keyboard = v;
    }
    if let Some(v) = s.keep_keyboard_zoom {
        t.keep_keyboard_zoom = v;
    }
    if let Some(v) = s.mouse_nav_buttons {
        t.mouse_nav_buttons = v;
    }
    if let Some(v) = s.external_keyboard_esc_passthrough {
        t.external_keyboard_esc_passthrough = v;
    }
    if let Some(v) = s.capture_system_keys {
        t.capture_system_keys = v;
    }
    if let Some(v) = s.host_gamepad {
        t.host_gamepad = v;
    }
    if let Some(v) = s.native_dual_sense {
        t.native_dual_sense = v;
    }
    if let Some(v) = s.multi_controller {
        t.multi_controller = v;
    }
    if let Some(v) = s.background_gamepad {
        t.background_gamepad = v;
    }
    if let Some(v) = s.swap_gamepad_face_buttons {
        t.swap_gamepad_face_buttons = v;
    }
    if let Some(v) = s.gamepad_deadzone_percent {
        t.gamepad_deadzone_percent = v;
    }
    if let Some(v) = s.mouse_emulation {
        t.mouse_emulation = v;
    }
    if let Some(v) = s.analog_scrolling {
        t.analog_scrolling = v;
    }
    if let Some(v) = s.osc_right_stick_mouse_look {
        t.osc_right_stick_mouse_look = v;
    }
    if let Some(v) = s.gamepad_touchpad_as_mouse {
        t.gamepad_touchpad_as_mouse = v;
    }
    if let Some(v) = s.gamepad_motion_sensors {
        t.gamepad_motion_sensors = v;
    }
    if let Some(v) = s.gamepad_motion_fallback {
        t.gamepad_motion_fallback = v;
    }
    if let Some(v) = &s.ds5_touchpad_zone_rect {
        t.ds5_touchpad_zone_rect = v.clone();
    }
    if let Some(g) = &s.gyro_assist {
        if let Some(v) = g.enabled {
            t.gyro_assist.enabled = v;
        }
        if let Some(v) = g.sensitivity {
            t.gyro_assist.sensitivity = v;
        }
        if let Some(v) = g.invert_x {
            t.gyro_assist.invert_x = v;
        }
        if let Some(v) = g.invert_y {
            t.gyro_assist.invert_y = v;
        }
        if let Some(v) = g.activation_key {
            t.gyro_assist.activation_key = v;
        }
    }
}

fn apply_collab_layer(
    t: &mut EffectiveCollaborationAndLifecycleProfile,
    s: &CollaborationAndLifecycleProfile,
) {
    if let Some(v) = s.share_clipboard_text {
        t.share_clipboard_text = v;
    }
    if let Some(v) = s.share_clipboard_image {
        t.share_clipboard_image = v;
    }
    if let Some(v) = s.virtual_file_drag {
        t.virtual_file_drag = v;
    }
    if let Some(v) = s.enable_pip {
        t.enable_pip = v;
    }
    if let Some(v) = s.stream_orientation {
        t.stream_orientation = v;
    }
    if let Some(ssh) = &s.ssh {
        apply_optional_string(&mut t.ssh.host, &ssh.host);
        if let Some(v) = ssh.port {
            t.ssh.port = v;
        }
        apply_optional_string(&mut t.ssh.user, &ssh.user);
        apply_optional_string(&mut t.ssh.platform, &ssh.platform);
    }
}

fn apply_presets_layer(t: &mut EffectiveBoundPresetsProfile, s: &BoundPresetsProfile) {
    if let Some(v) = &s.key_mapping_preset_id {
        t.key_mapping_preset_id = v.clone();
    }
    if let Some(v) = &s.shortcut_bar_preset_id {
        t.shortcut_bar_preset_id = v.clone();
    }
    if let Some(v) = &s.right_dock_preset_id {
        t.right_dock_preset_id = v.clone();
    }
    if let Some(v) = &s.osc_preset_id {
        t.osc_preset_id = v.clone();
    }
    if let Some(v) = s.show_onscreen_controls {
        t.show_onscreen_controls = v;
    }
    if let Some(v) = s.show_onscreen_keyboard {
        t.show_onscreen_keyboard = v;
    }
    if let Some(v) = s.show_custom_keys {
        t.show_custom_keys = v;
    }
    if let Some(v) = s.show_virtual_wasd {
        t.show_virtual_wasd = v;
    }
}

/// Resolve the effective stream profile using the 4-layer deterministic merge precedence:
/// `SchemaDefaults ⊕ defaults ⊕ host_override ⊕ WanOverride(if route ∈ {Wan, P2p})`.
pub fn resolve_effective_profile(
    defaults: &HostStreamProfile,
    host_override: &HostStreamProfile,
    route: NetworkRouteKind,
) -> EffectiveHostStreamProfile {
    let mut effective = EffectiveHostStreamProfile::default();
    apply_profile_layer(&mut effective, defaults);
    apply_profile_layer(&mut effective, host_override);

    if route.is_wan_like() && effective.video.wan_override.enabled {
        if let Some(res) = effective.video.wan_override.resolution.clone() {
            effective.video.resolution = res;
            // A fixed WAN resolution override supersedes MatchClient/MatchHost/SmartDisplay.
            effective.video.resolution_mode = ResolutionMode::Fixed;
        }
        if let Some(fps) = effective.video.wan_override.fps {
            effective.video.fps = fps;
        }
        if let Some(bitrate) = effective.video.wan_override.bitrate_kbps {
            effective.video.bitrate_kbps = bitrate;
        }
    }

    effective
}

/// Resolve the effective stream profile for a specific `host_uuid` inside a [`ClientNamespace`].
pub fn resolve_for_host(
    client: &ClientNamespace,
    host_uuid: &str,
    route: NetworkRouteKind,
) -> Result<EffectiveHostStreamProfile> {
    let host = client
        .find_host(host_uuid)
        .ok_or_else(|| SettingsError::HostNotFound(host_uuid.to_string()))?;
    Ok(resolve_effective_profile(
        &client.defaults,
        &host.settings,
        route,
    ))
}
