use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Read};
use std::path::PathBuf;
use zeroize::Zeroizing;

pub const MAX_STDIN_CONFIG_BYTES: u64 = 16 * 1024;

pub const VIDEO_FORMAT_H264: u32 = 0x0001;
pub const VIDEO_FORMAT_H264_HIGH8_444: u32 = 0x0004;
pub const VIDEO_FORMAT_H265: u32 = 0x0100;
pub const VIDEO_FORMAT_H265_MAIN10: u32 = 0x0200;
pub const VIDEO_FORMAT_H265_REXT8_444: u32 = 0x0400;
pub const VIDEO_FORMAT_H265_REXT10_444: u32 = 0x0800;
pub const VIDEO_FORMAT_AV1_MAIN8: u32 = 0x1000;
pub const VIDEO_FORMAT_AV1_MAIN10: u32 = 0x2000;
pub const VIDEO_FORMAT_AV1_HIGH8_444: u32 = 0x4000;
pub const VIDEO_FORMAT_AV1_HIGH10_444: u32 = 0x8000;

pub const AUDIO_CONFIGURATION_STEREO: i32 = (0x03 << 16) | (2 << 8) | 0xCA;
pub const AUDIO_CONFIGURATION_51_SURROUND: i32 = (0x3F << 16) | (6 << 8) | 0xCA;
pub const AUDIO_CONFIGURATION_71_SURROUND: i32 = (0x63F << 16) | (8 << 8) | 0xCA;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerConfig {
    pub endpoint: String,
    #[serde(default)]
    pub peer_address: Option<String>,
    #[serde(default)]
    pub rtsp_url: Option<String>,
    #[serde(default)]
    pub ri_key: [u8; 16],
    #[serde(default)]
    pub ri_key_hex: Option<String>,
    #[serde(default)]
    pub ri_key_id: u32,
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    #[serde(default = "default_fps")]
    pub fps: u16,
    #[serde(default = "default_codec")]
    pub codec: String,
    #[serde(default)]
    pub server_codec_modes: Option<u32>,
    #[serde(default = "default_bitrate_kbps")]
    pub bitrate_kbps: u32,
    #[serde(default = "default_audio_channels")]
    pub audio_channels: u8,
    #[serde(default = "default_display_mode")]
    pub display_mode: String,
    #[serde(default = "default_frame_pacing")]
    pub frame_pacing: String,
    #[serde(default = "default_true")]
    pub smart_super_screen: bool,
    #[serde(default)]
    pub privacy_screen: bool,
    #[serde(default)]
    pub lock_on_disconnect: bool,
    #[serde(default = "default_true")]
    pub capture_system_keys: bool,
    #[serde(default = "default_true")]
    pub desktop_mouse_mode: bool,
    #[serde(default = "default_app_version")]
    pub app_version: Option<String>,
    #[serde(default)]
    pub hdr: bool,
    #[serde(default)]
    pub enable_yuv444: bool,
    #[serde(default = "default_color_range")]
    pub color_range: String,
    #[serde(default)]
    pub show_performance_overlay: bool,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub headless: bool,
    #[serde(default)]
    pub headless_frames: Option<u64>,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub json_stats: bool,
    #[serde(default)]
    pub ipc_socket: Option<PathBuf>,
    #[serde(default)]
    pub packet_size: Option<i32>,
    #[serde(default)]
    pub streaming_remotely: i32,
    #[serde(default)]
    pub key_map: Option<String>,
    #[serde(default = "default_cursor_scale_percent")]
    pub cursor_scale_percent: u16,
}

fn default_cursor_scale_percent() -> u16 {
    100
}

fn default_width() -> u32 {
    1280
}
fn default_height() -> u32 {
    720
}
fn default_fps() -> u16 {
    60
}
fn default_codec() -> String {
    "auto".to_string()
}
fn default_bitrate_kbps() -> u32 {
    15_000
}
fn default_audio_channels() -> u8 {
    2
}
fn default_frame_pacing() -> String {
    "balanced".to_string()
}
fn default_display_mode() -> String {
    "windowed".to_string()
}
fn default_color_range() -> String {
    "auto".to_string()
}
fn default_true() -> bool {
    true
}
fn default_app_version() -> Option<String> {
    Some("7.1.431.-1".to_string())
}
fn default_timeout_secs() -> u64 {
    15
}

impl Default for PlayerConfig {
    fn default() -> Self {
        Self {
            endpoint: String::new(),
            peer_address: None,
            rtsp_url: None,
            ri_key: [0u8; 16],
            ri_key_hex: None,
            ri_key_id: 0,
            width: default_width(),
            height: default_height(),
            fps: default_fps(),
            codec: default_codec(),
            server_codec_modes: None,
            bitrate_kbps: default_bitrate_kbps(),
            audio_channels: default_audio_channels(),
            display_mode: default_display_mode(),
            frame_pacing: default_frame_pacing(),
            smart_super_screen: true,
            privacy_screen: false,
            lock_on_disconnect: false,
            capture_system_keys: true,
            desktop_mouse_mode: true,
            app_version: default_app_version(),
            hdr: false,
            enable_yuv444: false,
            color_range: default_color_range(),
            show_performance_overlay: false,
            title: None,
            headless: false,
            headless_frames: None,
            timeout_secs: default_timeout_secs(),
            json_stats: false,
            ipc_socket: None,
            packet_size: None,
            streaming_remotely: 2, // auto-detect LAN/WAN
            key_map: None,
            cursor_scale_percent: default_cursor_scale_percent(),
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum CliAction {
    Help,
    Version,
    ProbeCodecs,
    Run(Box<PlayerConfig>),
}

pub fn decode_hex_key(hex: &str) -> Result<[u8; 16], String> {
    let clean = hex.trim();
    if clean.len() != 32 {
        return Err(format!(
            "ri_key hex must be exactly 32 hex chars, got {}",
            clean.len()
        ));
    }
    let mut out = [0u8; 16];
    for (idx, chunk) in clean.as_bytes().chunks_exact(2).enumerate() {
        let s = std::str::from_utf8(chunk).map_err(|_| "invalid utf-8 in hex key".to_string())?;
        out[idx] = u8::from_str_radix(s, 16)
            .map_err(|_| format!("invalid hex byte '{s}' at index {idx}"))?;
    }
    Ok(out)
}

fn normalize_codec_name(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !matches!(c, '.' | '-' | '_' | ' ' | '\t'))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

impl PlayerConfig {
    pub fn from_json_slice(bytes: &[u8]) -> Result<Self, String> {
        let mut cfg: PlayerConfig =
            serde_json::from_slice(bytes).map_err(|e| format!("invalid player JSON config: {e}"))?;
        if let Some(hex) = cfg.ri_key_hex.clone() {
            if !hex.trim().is_empty() {
                cfg.ri_key = decode_hex_key(&hex)?;
            }
        }
        cfg.normalize_and_validate()?;
        Ok(cfg)
    }

    pub fn read_from_stdin() -> Result<Self, String> {
        let mut line = Zeroizing::new(Vec::new());
        io::stdin()
            .lock()
            .take(MAX_STDIN_CONFIG_BYTES + 1)
            .read_until(b'\n', &mut line)
            .map_err(|e| format!("failed reading stdin config: {e}"))?;
        if line.is_empty() || line.len() as u64 > MAX_STDIN_CONFIG_BYTES {
            return Err("invalid or oversized stdin player configuration".to_string());
        }
        Self::from_json_slice(&line)
    }

    pub fn normalize_and_validate(&mut self) -> Result<(), String> {
        if self.endpoint.trim().is_empty() {
            if let Some(peer) = &self.peer_address {
                if !peer.trim().is_empty() {
                    self.endpoint = peer.trim().to_string();
                }
            }
        }
        if self.endpoint.trim().is_empty() {
            return Err("missing --endpoint (or endpoint in stdin JSON)".to_string());
        }
        if !(320..=8192).contains(&self.width)
            || !(240..=8192).contains(&self.height)
            || self.width % 2 != 0
            || self.height % 2 != 0
        {
            return Err(format!(
                "invalid stream dimensions {}x{} (must be even, W 320-8192, H 240-8192)",
                self.width, self.height
            ));
        }
        if self.fps == 0 || self.fps > 360 {
            return Err(format!("invalid fps {}", self.fps));
        }
        if self.bitrate_kbps == 0 {
            self.bitrate_kbps = default_bitrate_kbps();
        }
        if !matches!(self.audio_channels, 2 | 6 | 8) {
            return Err(format!(
                "unsupported audio channels {}, expected 2, 6, or 8",
                self.audio_channels
            ));
        }
        if let Some(frames) = self.headless_frames {
            if frames == 0 {
                return Err("headless_frames must be a positive integer (>= 1)".to_string());
            }
            self.headless = true;
        }
        if self.ipc_socket.is_none() {
            if let Ok(env_sock) = std::env::var("PIULINK_PLAYER_IPC_SOCKET") {
                if !env_sock.trim().is_empty() {
                    self.ipc_socket = Some(PathBuf::from(env_sock.trim()));
                }
            }
        }
        if let Some(ref mut spec) = self.key_map {
            let trimmed = spec.trim().to_string();
            if trimmed.is_empty() {
                self.key_map = None;
            } else {
                *spec = trimmed;
            }
        }
        if self.key_map.is_none() {
            if let Ok(env_spec) = std::env::var("PIULINK_KEY_MAP") {
                let trimmed = env_spec.trim();
                if !trimmed.is_empty() {
                    self.key_map = Some(trimmed.to_string());
                }
            }
        }
        if self.color_range.trim().is_empty() || self.color_range.trim().eq_ignore_ascii_case("auto") {
            if let Ok(env_range) = std::env::var("PIULINK_COLOR_RANGE") {
                let normalized = env_range.trim().to_ascii_lowercase();
                if matches!(normalized.as_str(), "auto" | "limited" | "full") {
                    self.color_range = normalized;
                }
            }
        } else {
            let normalized = self.color_range.trim().to_ascii_lowercase();
            if !matches!(normalized.as_str(), "auto" | "limited" | "full") {
                return Err(format!(
                    "invalid color_range '{}', expected auto|limited|full",
                    self.color_range
                ));
            }
            self.color_range = normalized;
        }
        if self.frame_pacing.trim().is_empty() {
            self.frame_pacing = default_frame_pacing();
        } else {
            let normalized = self.frame_pacing.trim().to_ascii_lowercase();
            self.frame_pacing = match normalized.as_str() {
                "lowest_latency" | "lowest-latency" | "lowestlatency" => {
                    "lowest_latency".to_string()
                }
                "smoothest_video" | "smoothest-video" | "smoothestvideo" | "smoothest" => {
                    "smoothest_video".to_string()
                }
                "balanced" => "balanced".to_string(),
                other => {
                    return Err(format!(
                        "invalid frame_pacing '{other}', expected balanced|lowest_latency|smoothest_video"
                    ))
                }
            };
        }
        self.cursor_scale_percent = self.cursor_scale_percent.clamp(1, 200);
        Ok(())
    }

    pub fn target_host(&self) -> String {
        let raw = self
            .peer_address
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.endpoint)
            .trim();
        // Strip port if host:port (careful with IPv6 [addr]:port)
        if let Some(rest) = raw.strip_prefix('[') {
            if let Some((host, _)) = rest.split_once(']') {
                return host.to_string();
            }
        }
        if raw.matches(':').count() == 1 {
            if let Some((host, _port)) = raw.split_once(':') {
                return host.to_string();
            }
        }
        raw.to_string()
    }

    pub fn supported_video_formats(&self) -> u32 {
        self.decodable_video_formats(true, true, true)
    }

    pub fn decodable_video_formats(&self, h264: bool, hevc: bool, av1: bool) -> u32 {
        let codec = normalize_codec_name(&self.codec);
        let mut mask = match codec.as_str() {
            "h264" | "avc" => VIDEO_FORMAT_H264,
            "hevc" | "h265" => {
                let mut m = VIDEO_FORMAT_H265;
                if self.hdr {
                    m |= VIDEO_FORMAT_H265_MAIN10;
                }
                m
            }
            "av1" => {
                let mut m = VIDEO_FORMAT_AV1_MAIN8;
                if self.hdr {
                    m |= VIDEO_FORMAT_AV1_MAIN10;
                }
                m
            }
            _ => {
                let mut m = VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265 | VIDEO_FORMAT_AV1_MAIN8;
                if self.hdr {
                    m |= VIDEO_FORMAT_H265_MAIN10 | VIDEO_FORMAT_AV1_MAIN10;
                }
                m
            }
        };
        if !h264 {
            mask &= !VIDEO_FORMAT_H264;
        }
        if !hevc {
            mask &= !(VIDEO_FORMAT_H265 | VIDEO_FORMAT_H265_MAIN10);
        }
        if !av1 {
            mask &= !(VIDEO_FORMAT_AV1_MAIN8 | VIDEO_FORMAT_AV1_MAIN10);
        }
        if self.enable_yuv444 {
            if mask & VIDEO_FORMAT_H264 != 0 {
                mask |= VIDEO_FORMAT_H264_HIGH8_444;
            }
            if mask & VIDEO_FORMAT_H265 != 0 {
                mask |= VIDEO_FORMAT_H265_REXT8_444;
                if self.hdr {
                    mask |= VIDEO_FORMAT_H265_REXT10_444;
                }
            }
            if mask & VIDEO_FORMAT_AV1_MAIN8 != 0 {
                mask |= VIDEO_FORMAT_AV1_HIGH8_444;
                if self.hdr {
                    mask |= VIDEO_FORMAT_AV1_HIGH10_444;
                }
            }
        }
        mask
    }

    pub fn audio_configuration(&self) -> i32 {
        match self.audio_channels {
            6 => AUDIO_CONFIGURATION_51_SURROUND,
            8 => AUDIO_CONFIGURATION_71_SURROUND,
            _ => AUDIO_CONFIGURATION_STEREO,
        }
    }

    pub fn window_title(&self) -> String {
        self.title
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("PiuLink — {}", self.target_host()))
    }

    pub fn is_fullscreen(&self) -> bool {
        matches!(
            self.display_mode.trim().to_ascii_lowercase().as_str(),
            "fullscreen" | "borderless"
        )
    }
}

pub fn parse_cli_args(args: &[String]) -> Result<CliAction, String> {
    if args.is_empty() {
        return Ok(CliAction::Help);
    }

    let mut use_stdin = false;
    let mut cfg = PlayerConfig::default();
    let mut has_endpoint_override = false;
    let mut cli_timeout_secs: Option<u64> = None;
    let mut cli_cursor_scale: Option<u16> = None;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "--probe-codecs" => return Ok(CliAction::ProbeCodecs),
            "--stdin-config" => use_stdin = true,
            "--endpoint" => {
                i += 1;
                cfg.endpoint = args
                    .get(i)
                    .ok_or("--endpoint requires a value")?
                    .to_string();
                has_endpoint_override = true;
            }
            "--peer-address" => {
                i += 1;
                cfg.peer_address = Some(
                    args.get(i)
                        .ok_or("--peer-address requires a value")?
                        .to_string(),
                );
            }
            "--rtsp-url" => {
                i += 1;
                cfg.rtsp_url = Some(
                    args.get(i)
                        .ok_or("--rtsp-url requires a value")?
                        .to_string(),
                );
            }
            "--ri-key" => {
                i += 1;
                let hex = args.get(i).ok_or("--ri-key requires 32 hex chars")?;
                cfg.ri_key = decode_hex_key(hex)?;
            }
            "--ri-key-id" => {
                i += 1;
                cfg.ri_key_id = args
                    .get(i)
                    .ok_or("--ri-key-id requires a u32")?
                    .parse()
                    .map_err(|_| "--ri-key-id must be an integer")?;
            }
            "--width" => {
                i += 1;
                cfg.width = args
                    .get(i)
                    .ok_or("--width requires a value")?
                    .parse()
                    .map_err(|_| "--width must be an integer")?;
            }
            "--height" => {
                i += 1;
                cfg.height = args
                    .get(i)
                    .ok_or("--height requires a value")?
                    .parse()
                    .map_err(|_| "--height must be an integer")?;
            }
            "--fps" => {
                i += 1;
                cfg.fps = args
                    .get(i)
                    .ok_or("--fps requires a value")?
                    .parse()
                    .map_err(|_| "--fps must be an integer")?;
            }
            "--bitrate" => {
                i += 1;
                cfg.bitrate_kbps = args
                    .get(i)
                    .ok_or("--bitrate requires kbps")?
                    .parse()
                    .map_err(|_| "--bitrate must be an integer")?;
            }
            "--codec" => {
                i += 1;
                cfg.codec = args
                    .get(i)
                    .ok_or("--codec requires h264|hevc|av1|auto")?
                    .to_string();
            }
            "--server-codec-modes" => {
                i += 1;
                cfg.server_codec_modes = Some(
                    args.get(i)
                        .ok_or("--server-codec-modes requires a u32")?
                        .parse()
                        .map_err(|_| "--server-codec-modes must be an integer")?,
                );
            }
            "--audio-channels" => {
                i += 1;
                cfg.audio_channels = args
                    .get(i)
                    .ok_or("--audio-channels requires 2|6|8")?
                    .parse()
                    .map_err(|_| "--audio-channels must be an integer")?;
            }
            "--app-version" => {
                i += 1;
                cfg.app_version = Some(
                    args.get(i)
                        .ok_or("--app-version requires a value")?
                        .to_string(),
                );
            }
            "--display-mode" => {
                i += 1;
                cfg.display_mode = args
                    .get(i)
                    .ok_or("--display-mode requires windowed|fullscreen|borderless")?
                    .to_string();
            }
            "--frame-pacing" => {
                i += 1;
                cfg.frame_pacing = args
                    .get(i)
                    .ok_or("--frame-pacing requires balanced|lowest_latency|smoothest_video")?
                    .to_string();
            }
            "--smart-super-screen" => cfg.smart_super_screen = true,
            "--no-smart-super-screen" => cfg.smart_super_screen = false,
            "--privacy-screen" => cfg.privacy_screen = true,
            "--no-privacy-screen" => cfg.privacy_screen = false,
            "--lock-on-disconnect" => cfg.lock_on_disconnect = true,
            "--no-lock-on-disconnect" => cfg.lock_on_disconnect = false,
            "--capture-system-keys" => cfg.capture_system_keys = true,
            "--no-capture-system-keys" => cfg.capture_system_keys = false,
            "--title" => {
                i += 1;
                cfg.title = Some(args.get(i).ok_or("--title requires a value")?.to_string());
            }
            "--desktop-mouse" => cfg.desktop_mouse_mode = true,
            "--relative-mouse" => cfg.desktop_mouse_mode = false,
            "--hdr" => cfg.hdr = true,
            "--yuv444" => cfg.enable_yuv444 = true,
            "--color-range" => {
                i += 1;
                cfg.color_range = args
                    .get(i)
                    .ok_or("--color-range requires auto|limited|full")?
                    .to_string();
            }
            "--stats-overlay" => cfg.show_performance_overlay = true,
            "--headless" | "--headless-smoke" => cfg.headless = true,
            "--headless-frames" => {
                i += 1;
                let count: u64 = args
                    .get(i)
                    .ok_or("--headless-frames requires a count")?
                    .parse()
                    .map_err(|_| "--headless-frames must be a positive integer")?;
                if count == 0 {
                    return Err("--headless-frames must be a positive integer".to_string());
                }
                cfg.headless_frames = Some(count);
                cfg.headless = true;
            }
            "--timeout-secs" => {
                i += 1;
                let secs: u64 = args
                    .get(i)
                    .ok_or("--timeout-secs requires seconds")?
                    .parse()
                    .map_err(|_| "--timeout-secs must be an integer")?;
                cfg.timeout_secs = secs;
                cli_timeout_secs = Some(secs);
            }
            "--json-stats" => cfg.json_stats = true,
            "--ipc-socket" => {
                i += 1;
                cfg.ipc_socket = Some(PathBuf::from(
                    args.get(i).ok_or("--ipc-socket requires a path")?,
                ));
            }
            "--packet-size" => {
                i += 1;
                cfg.packet_size = Some(
                    args.get(i)
                        .ok_or("--packet-size requires bytes")?
                        .parse()
                        .map_err(|_| "--packet-size must be an integer")?,
                );
            }
            "--key-map" => {
                i += 1;
                cfg.key_map = Some(
                    args.get(i)
                        .ok_or("--key-map requires a mapping spec")?
                        .to_string(),
                );
            }
            "--cursor-scale" => {
                i += 1;
                let pct: u16 = args
                    .get(i)
                    .ok_or("--cursor-scale requires an integer 1..=200")?
                    .parse()
                    .map_err(|_| "--cursor-scale must be an integer 1..=200")?;
                let clamped = pct.clamp(1, 200);
                cfg.cursor_scale_percent = clamped;
                cli_cursor_scale = Some(clamped);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
        i += 1;
    }

    if use_stdin {
        let mut stdin_cfg = PlayerConfig::read_from_stdin()?;
        // Allow CLI overrides on top of stdin JSON for smoke/automation
        if cfg.headless {
            stdin_cfg.headless = true;
        }
        if let Some(frames) = cfg.headless_frames {
            stdin_cfg.headless_frames = Some(frames);
            stdin_cfg.headless = true;
        }
        if let Some(secs) = cli_timeout_secs {
            stdin_cfg.timeout_secs = secs;
        }
        if cfg.json_stats {
            stdin_cfg.json_stats = true;
        }
        if let Some(sock) = cfg.ipc_socket {
            stdin_cfg.ipc_socket = Some(sock);
        }
        if let Some(key_map) = cfg.key_map {
            stdin_cfg.key_map = Some(key_map);
        }
        if let Some(scale) = cli_cursor_scale {
            stdin_cfg.cursor_scale_percent = scale;
        }
        if has_endpoint_override {
            stdin_cfg.endpoint = cfg.endpoint;
        }
        stdin_cfg.normalize_and_validate()?;
        return Ok(CliAction::Run(Box::new(stdin_cfg)));
    }

    cfg.normalize_and_validate()?;
    Ok(CliAction::Run(Box::new(cfg)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_flags_and_defaults() {
        let args: Vec<String> = [
            "--endpoint",
            "127.0.0.1:47989",
            "--rtsp-url",
            "rtsp://127.0.0.1:48010",
            "--ri-key",
            "00112233445566778899aabbccddeeff",
            "--ri-key-id",
            "42",
            "--width",
            "1920",
            "--height",
            "1080",
            "--fps",
            "120",
            "--codec",
            "hevc",
            "--headless-frames",
            "10",
            "--json-stats",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();

        let CliAction::Run(cfg) = parse_cli_args(&args).expect("parse") else {
            panic!("expected Run");
        };
        assert_eq!(cfg.target_host(), "127.0.0.1");
        assert_eq!(cfg.rtsp_url.as_deref(), Some("rtsp://127.0.0.1:48010"));
        assert_eq!(
            cfg.ri_key,
            [
                0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
                0xee, 0xff
            ]
        );
        assert_eq!(cfg.ri_key_id, 42);
        assert_eq!(cfg.width, 1920);
        assert_eq!(cfg.height, 1080);
        assert_eq!(cfg.fps, 120);
        assert_eq!(cfg.supported_video_formats(), VIDEO_FORMAT_H265);
        assert!(cfg.headless);
        assert_eq!(cfg.headless_frames, Some(10));
        assert!(cfg.json_stats);
    }

    #[test]
    fn parses_windows_player_compatible_json() {
        let raw = br#"{
            "endpoint": "192.168.1.30:47989",
            "rtspUrl": "rtsp://192.168.1.30:48010",
            "riKey": [1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16],
            "riKeyId": 77,
            "width": 2560,
            "height": 1440,
            "fps": 60,
            "codec": "av1",
            "bitrateKbps": 30000,
            "audioChannels": 6,
            "displayMode": "fullscreen",
            "desktopMouseMode": false,
            "hdr": true,
            "showPerformanceOverlay": true
        }"#;
        let cfg = PlayerConfig::from_json_slice(raw).expect("json");
        assert_eq!(cfg.target_host(), "192.168.1.30");
        assert_eq!(cfg.ri_key[0], 1);
        assert_eq!(cfg.ri_key[15], 16);
        assert_eq!(cfg.audio_configuration(), AUDIO_CONFIGURATION_51_SURROUND);
        assert!(cfg.is_fullscreen());
        assert!(!cfg.desktop_mouse_mode);
        assert_eq!(
            cfg.supported_video_formats(),
            VIDEO_FORMAT_AV1_MAIN8 | VIDEO_FORMAT_AV1_MAIN10
        );
    }

    #[test]
    fn parses_ri_key_hex_in_json() {
        let raw = br#"{
            "endpoint": "[::1]:47989",
            "riKeyHex": "ff00aa5511223344556677889900aabb"
        }"#;
        let cfg = PlayerConfig::from_json_slice(raw).expect("json");
        assert_eq!(cfg.target_host(), "::1");
        assert_eq!(cfg.ri_key[0], 0xff);
        assert_eq!(cfg.ri_key[15], 0xbb);
    }

    #[test]
    fn rejects_bad_dimensions_and_hex() {
        assert!(decode_hex_key("1234").is_err());
        assert!(decode_hex_key("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz").is_err());
        let mut cfg = PlayerConfig {
            endpoint: "127.0.0.1".into(),
            width: 0,
            ..Default::default()
        };
        assert!(cfg.normalize_and_validate().is_err());
    }

    #[test]
    fn preserves_session_preference_fields_in_json() {
        let raw = br#"{
            "endpoint": "192.168.1.30:47989",
            "framePacing": "lowest_latency",
            "smartSuperScreen": false,
            "privacyScreen": true,
            "lockOnDisconnect": true,
            "captureSystemKeys": false
        }"#;
        let cfg = PlayerConfig::from_json_slice(raw).expect("json");
        assert_eq!(cfg.frame_pacing, "lowest_latency");
        assert!(!cfg.smart_super_screen);
        assert!(cfg.privacy_screen);
        assert!(cfg.lock_on_disconnect);
        assert!(!cfg.capture_system_keys);

        let defaults = PlayerConfig::from_json_slice(br#"{"endpoint":"192.168.1.30:47989"}"#)
            .expect("defaults");
        assert_eq!(defaults.frame_pacing, "balanced");
        assert!(defaults.smart_super_screen);
        assert!(!defaults.privacy_screen);
        assert!(!defaults.lock_on_disconnect);
        assert!(defaults.capture_system_keys);
    }

    #[test]
    fn parses_key_map_from_cli_and_json() {
        let args: Vec<String> = [
            "--endpoint",
            "127.0.0.1:47989",
            "--key-map",
            "162=91,91=162",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();

        let CliAction::Run(cfg) = parse_cli_args(&args).expect("parse") else {
            panic!("expected Run");
        };
        assert_eq!(cfg.key_map.as_deref(), Some("162=91,91=162"));

        let raw = br#"{
            "endpoint": "192.168.1.30:47989",
            "keyMap": "20=162,65=66,66=65"
        }"#;
        let json_cfg = PlayerConfig::from_json_slice(raw).expect("json");
        assert_eq!(json_cfg.key_map.as_deref(), Some("20=162,65=66,66=65"));
    }

    #[test]
    fn codec_mask_excludes_unavailable_software_decoders() {
        let mut cfg = PlayerConfig { codec: "auto".into(), hdr: true, enable_yuv444: true, ..Default::default() };
        assert_eq!(cfg.decodable_video_formats(true, false, false),
            VIDEO_FORMAT_H264 | VIDEO_FORMAT_H264_HIGH8_444);
        cfg.codec = "av1".into();
        assert_eq!(cfg.decodable_video_formats(true, true, false), 0);
    }

    #[test]
    fn codec_normalization_handles_ui_dotted_and_spaced_variants() {
        for raw in ["H.264", "h.264", "h264", "H-264", "H 264", "h_264", "AVC", " avc "] {
            let mut cfg = PlayerConfig::default();
            cfg.codec = raw.into();
            assert_eq!(
                cfg.supported_video_formats(),
                VIDEO_FORMAT_H264,
                "expected strict H.264 mask for codec '{raw}'"
            );
        }
        for raw in ["H.265", "h.265", "h265", "H-265", "H 265", "h_265", "HEVC", " hevc "] {
            let mut cfg = PlayerConfig::default();
            cfg.codec = raw.into();
            assert_eq!(
                cfg.supported_video_formats(),
                VIDEO_FORMAT_H265,
                "expected HEVC mask for codec '{raw}'"
            );
        }
        for raw in ["AV1", "av1", "av-1", "av_1", "av 1"] {
            let mut cfg = PlayerConfig::default();
            cfg.codec = raw.into();
            assert_eq!(
                cfg.supported_video_formats(),
                VIDEO_FORMAT_AV1_MAIN8,
                "expected AV1 mask for codec '{raw}'"
            );
        }
    }

    #[test]
    fn parses_and_clamps_cursor_scale_percent() {
        let args: Vec<String> = ["--endpoint", "127.0.0.1:48989", "--cursor-scale", "1"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let CliAction::Run(cfg) = parse_cli_args(&args).expect("parse 1%") else {
            panic!("expected Run");
        };
        assert_eq!(cfg.cursor_scale_percent, 1);

        let args_hi: Vec<String> = ["--endpoint", "127.0.0.1:48989", "--cursor-scale", "999"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let CliAction::Run(cfg_hi) = parse_cli_args(&args_hi).expect("parse clamped high") else {
            panic!("expected Run");
        };
        assert_eq!(cfg_hi.cursor_scale_percent, 200);

        let json_zero = PlayerConfig::from_json_slice(
            br#"{"endpoint":"127.0.0.1:48989","cursorScalePercent":0}"#,
        )
        .expect("json zero clamps to 1");
        assert_eq!(json_zero.cursor_scale_percent, 1);

        let json_default =
            PlayerConfig::from_json_slice(br#"{"endpoint":"127.0.0.1:48989"}"#).expect("default");
        assert_eq!(json_default.cursor_scale_percent, 100);
    }
}
