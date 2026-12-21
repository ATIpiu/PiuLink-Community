use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodecPref {
    #[default]
    Auto,
    H264,
    Hevc,
    Av1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AudioConfigPref {
    #[default]
    Stereo,
    Surround51,
    Surround71,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FramePacingPref {
    #[default]
    Balanced,
    LowestLatency,
    SmoothestVideo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionMode {
    #[default]
    Fixed,
    MatchHost,
    MatchClient,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPrefs {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub resolution_mode: ResolutionMode,
    pub fps: u32,
    pub bitrate_kbps: u32,
    #[serde(default)]
    pub codec: VideoCodecPref,
    #[serde(default)]
    pub audio_config: AudioConfigPref,
    #[serde(default)]
    pub frame_pacing: FramePacingPref,
    #[serde(default)]
    pub hdr_enabled: bool,
    #[serde(default)]
    pub play_audio_on_host: bool,
    #[serde(default = "default_true")]
    pub optimize_game_settings: bool,
    #[serde(default = "default_true")]
    pub stretch_video: bool,
    #[serde(default)]
    pub enable_pip: bool,
    #[serde(default)]
    pub preferred_display_id: Option<String>,
}

fn default_true() -> bool {
    true
}

impl Default for StreamPrefs {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            resolution_mode: ResolutionMode::Fixed,
            fps: 60,
            bitrate_kbps: 20_000,
            codec: VideoCodecPref::Auto,
            audio_config: AudioConfigPref::Stereo,
            frame_pacing: FramePacingPref::Balanced,
            hdr_enabled: false,
            play_audio_on_host: false,
            optimize_game_settings: true,
            stretch_video: true,
            enable_pip: false,
            preferred_display_id: None,
        }
    }
}

impl StreamPrefs {
    pub const MIN_DIMENSION: u32 = 320;
    pub const MAX_DIMENSION: u32 = 7680;
    pub const MIN_FPS: u32 = 15;
    pub const MAX_FPS: u32 = 240;
    pub const MIN_BITRATE_KBPS: u32 = 500;
    pub const MAX_BITRATE_KBPS: u32 = 500_000;

    pub fn validate(&self) -> Result<()> {
        if self.resolution_mode == ResolutionMode::Fixed {
            if self.width < Self::MIN_DIMENSION || self.width > Self::MAX_DIMENSION {
                bail!(
                    "width {} out of range [{}..={}]",
                    self.width,
                    Self::MIN_DIMENSION,
                    Self::MAX_DIMENSION
                );
            }
            if self.height < Self::MIN_DIMENSION || self.height > Self::MAX_DIMENSION {
                bail!(
                    "height {} out of range [{}..={}]",
                    self.height,
                    Self::MIN_DIMENSION,
                    Self::MAX_DIMENSION
                );
            }
            if self.width % 2 != 0 || self.height % 2 != 0 {
                bail!(
                    "resolution {}x{} must have even width and height",
                    self.width,
                    self.height
                );
            }
        }
        if self.fps < Self::MIN_FPS || self.fps > Self::MAX_FPS {
            bail!(
                "fps {} out of range [{}..={}]",
                self.fps,
                Self::MIN_FPS,
                Self::MAX_FPS
            );
        }
        if self.bitrate_kbps < Self::MIN_BITRATE_KBPS || self.bitrate_kbps > Self::MAX_BITRATE_KBPS {
            bail!(
                "bitrate_kbps {} out of range [{}..={}]",
                self.bitrate_kbps,
                Self::MIN_BITRATE_KBPS,
                Self::MAX_BITRATE_KBPS
            );
        }
        if self.hdr_enabled && self.codec == VideoCodecPref::H264 {
            bail!("HDR requires HEVC, AV1, or Auto codec");
        }
        Ok(())
    }

    pub fn to_json(&self) -> Result<String> {
        self.validate()?;
        serde_json::to_string_pretty(self).context("serialize stream prefs")
    }

    pub fn from_json(raw: &str) -> Result<Self> {
        let prefs: Self = serde_json::from_str(raw).context("deserialize stream prefs")?;
        prefs.validate()?;
        Ok(prefs)
    }

    pub fn save_to_file(&self, path: &Path) -> Result<()> {
        let json = self.to_json()?;
        crate::write_file_atomic(path, json.as_bytes())
            .with_context(|| format!("write stream prefs to {}", path.display()))
    }

    pub fn load_from_file(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("read stream prefs from {}", path.display()))?;
        Self::from_json(&raw)
    }
}
