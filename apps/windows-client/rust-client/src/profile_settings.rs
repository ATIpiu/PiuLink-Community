use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

/// Preferences shared with the stored Windows StreamProfile JSON format.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StreamExtras {
    pub gather_windows: bool,
    pub content_adaptive: bool,
    pub show_performance_overlay: bool,
    #[serde(default)]
    pub hud_mode: String,
    #[serde(default)]
    pub last_active_hud_mode: String,
    pub frame_pacing: bool,
    pub multi_controller: bool,
    pub mute_on_focus_loss: bool,
    pub auto_microphone_on_demand: bool,
    pub background_gamepad: bool,
    pub host_gamepad: String,
    pub microphone_backend: String,
    pub swap_gamepad_face_buttons: bool,
    #[serde(rename = "enableYuv444")]
    pub enable_yuv444: bool,
    pub capture_system_keys: String,
    pub show_virtual_gamepad: bool,
    pub color_range: String,
    pub gamepad_deadzone_percent: u8,
    pub display_scale_percent: u16,
    pub hold_quality_on_loss: bool,
    #[serde(default = "default_true")]
    pub clipboard_privacy_filter: bool,
    #[serde(default = "default_true")]
    pub virtual_file_drag: bool,
}

impl Default for StreamExtras {
    fn default() -> Self {
        Self {
            gather_windows: false,
            content_adaptive: false,
            show_performance_overlay: true,
            hud_mode: String::new(),
            last_active_hud_mode: String::new(),
            frame_pacing: false,
            multi_controller: true,
            mute_on_focus_loss: false,
            auto_microphone_on_demand: false,
            background_gamepad: false,
            host_gamepad: String::new(),
            microphone_backend: String::new(),
            swap_gamepad_face_buttons: false,
            enable_yuv444: false,
            capture_system_keys: "fullscreen".into(),
            show_virtual_gamepad: false,
            color_range: "auto".into(),
            gamepad_deadzone_percent: 7,
            display_scale_percent: 0,
            hold_quality_on_loss: false,
            clipboard_privacy_filter: true,
            virtual_file_drag: true,
        }
    }
}

impl StreamExtras {
    pub const KEY_MODES: [&str; 3] = ["never", "fullscreen", "always"];
    pub const COLOR_RANGES: [&str; 3] = ["auto", "limited", "full"];
    pub const SCALES: [u16; 13] = [
        0, 100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500,
    ];

    fn normalize_hud_mode(mode: &str) -> Option<&'static str> {
        match mode.trim().to_ascii_lowercase().as_str() {
            "off" => Some("off"),
            "simple" => Some("simple"),
            "detailed" => Some("detailed"),
            _ => None,
        }
    }

    /// Resolves the persisted tri-state HUD mode, falling back to the legacy
    /// boolean for profiles written before `hudMode` existed.
    pub fn effective_hud_mode(&self) -> &'static str {
        Self::normalize_hud_mode(&self.hud_mode)
            .unwrap_or(if self.show_performance_overlay { "simple" } else { "off" })
    }

    pub fn set_hud_mode(&mut self, mode: &str) -> bool {
        let Some(canonical) = Self::normalize_hud_mode(mode) else {
            return false;
        };
        if canonical != "off" {
            self.last_active_hud_mode = canonical.to_string();
        }
        self.hud_mode = canonical.to_string();
        self.show_performance_overlay = canonical != "off";
        true
    }

    /// Keeps the settings-page switch and the tri-state mode in one source of truth.
    pub fn set_performance_overlay_enabled(&mut self, enabled: bool) {
        if enabled {
            let current = self.effective_hud_mode();
            let restored = if current == "detailed" {
                "detailed"
            } else {
                match Self::normalize_hud_mode(&self.last_active_hud_mode) {
                    Some("detailed") => "detailed",
                    _ => "simple",
                }
            };
            self.hud_mode = restored.into();
            self.last_active_hud_mode = restored.into();
        } else {
            let current = self.effective_hud_mode();
            if current != "off" {
                self.last_active_hud_mode = current.into();
            }
            self.hud_mode = "off".into();
        }
        self.show_performance_overlay = enabled;
    }

    pub fn validate(&self) -> Result<(), String> {
        if !Self::KEY_MODES.contains(&self.capture_system_keys.as_str())
            || !Self::COLOR_RANGES.contains(&self.color_range.as_str())
            || !matches!(self.microphone_backend.as_str(), "" | "wasapi" | "usbip")
            || !matches!(self.host_gamepad.as_str(), "" | "auto" | "x360" | "ds4" | "ds5")
            || self.gamepad_deadzone_percent > 20
            || !Self::SCALES.contains(&self.display_scale_percent)
            || (!self.hud_mode.trim().is_empty()
                && Self::normalize_hud_mode(&self.hud_mode).is_none())
            || (!self.last_active_hud_mode.trim().is_empty()
                && !matches!(
                    Self::normalize_hud_mode(&self.last_active_hud_mode),
                    Some("simple" | "detailed")
                ))
        {
            return Err("请检查高级连接设置中的快捷键、色彩范围、HUD 模式、摇杆死区和显示缩放。".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_classic_preference_names() {
        let extras = serde_json::from_str::<StreamExtras>(
            r#"{"enableYuv444":true,"displayScalePercent":150,"captureSystemKeys":"always","holdQualityOnLoss":true}"#,
        ).unwrap();
        assert!(extras.enable_yuv444);
        assert!(extras.show_performance_overlay);
        assert_eq!(extras.effective_hud_mode(), "simple");
        assert!(!extras.auto_microphone_on_demand);
        assert!(extras.hold_quality_on_loss);
        assert_eq!(extras.display_scale_percent, 150);
        assert_eq!(extras.capture_system_keys, "always");
        let output = serde_json::to_value(&extras).unwrap();
        assert_eq!(output["enableYuv444"], true);
        assert!(extras.validate().is_ok());
        assert!(StreamExtras {
            display_scale_percent: 109,
            ..extras
        }
        .validate()
        .is_err());
    }

    #[test]
    fn hud_mode_round_trips_and_keeps_legacy_boolean_in_sync() {
        let legacy_off = serde_json::from_str::<StreamExtras>(
            r#"{"showPerformanceOverlay":false}"#,
        )
        .unwrap();
        assert_eq!(legacy_off.effective_hud_mode(), "off");

        let mut extras = StreamExtras::default();
        assert!(extras.set_hud_mode("detailed"));
        assert!(extras.show_performance_overlay);
        assert_eq!(extras.effective_hud_mode(), "detailed");
        let output = serde_json::to_value(&extras).unwrap();
        assert_eq!(output["hudMode"], "detailed");
        assert_eq!(output["showPerformanceOverlay"], true);

        extras.set_performance_overlay_enabled(false);
        assert_eq!(extras.effective_hud_mode(), "off");
        assert!(!extras.show_performance_overlay);
        assert_eq!(extras.last_active_hud_mode, "detailed");
        extras.set_performance_overlay_enabled(true);
        assert_eq!(extras.effective_hud_mode(), "detailed");
        assert!(extras.show_performance_overlay);
        assert!(extras.validate().is_ok());

        // Switching explicitly to simple updates last_active_hud_mode.
        assert!(extras.set_hud_mode("simple"));
        extras.set_performance_overlay_enabled(false);
        assert_eq!(extras.effective_hud_mode(), "off");
        extras.set_performance_overlay_enabled(true);
        assert_eq!(extras.effective_hud_mode(), "simple");

        // Profiles written before lastActiveHudMode existed still preserve detailed across off/on.
        let mut legacy_detailed =
            serde_json::from_str::<StreamExtras>(r#"{"hudMode":"detailed"}"#).unwrap();
        legacy_detailed.set_performance_overlay_enabled(false);
        assert_eq!(legacy_detailed.effective_hud_mode(), "off");
        legacy_detailed.set_performance_overlay_enabled(true);
        assert_eq!(legacy_detailed.effective_hud_mode(), "detailed");

        assert!(!extras.set_hud_mode("invalid"));
        assert_eq!(extras.effective_hud_mode(), "simple");
    }
}
