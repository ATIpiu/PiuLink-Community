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
    pub content_adaptive: bool,
    #[serde(skip)]
    pub content_adaptive_explicit: Option<bool>,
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
    #[serde(default = "default_streaming_remotely")]
    pub streaming_remotely: i32,
    #[serde(default)]
    pub keep_awake: bool,
    #[serde(default)]
    pub swap_gamepad_buttons: bool,
    #[serde(default)]
    pub audio_on_host: bool,
    #[serde(default = "default_true")]
    pub game_optimization: bool,
    #[serde(default = "default_true")]
    pub vsync: bool,
    #[serde(default)]
    pub frame_pacing: bool,
    #[serde(default = "default_true")]
    pub multi_controller: bool,
    #[serde(default)]
    pub mute_on_focus_loss: bool,
    #[serde(default)]
    pub background_gamepad: bool,
    #[serde(default)]
    pub quit_after: bool,
    #[serde(default = "default_capture_system_keys")]
    pub capture_system_keys: String,
    #[serde(default = "default_cursor_scale")]
    pub cursor_scale_percent: i32,
    #[serde(default)]
    pub key_map: Option<String>,
    #[serde(default)]
    pub app_name: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub host_pin: Option<String>,
    #[serde(default)]
    pub https_port: Option<u16>,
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
fn default_display_mode() -> String {
    "windowed".to_string()
}
fn default_color_range() -> String {
    "auto".to_string()
}
fn default_cursor_scale() -> i32 { 100 }

fn default_capture_system_keys() -> String {
    "always".to_string()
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
fn default_streaming_remotely() -> i32 {
    2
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
            desktop_mouse_mode: true,
            app_version: default_app_version(),
            hdr: false,
            enable_yuv444: false,
            color_range: default_color_range(),
            content_adaptive: false,
            content_adaptive_explicit: None,
            show_performance_overlay: false,
            title: None,
            headless: false,
            headless_frames: None,
            timeout_secs: default_timeout_secs(),
            json_stats: false,
            ipc_socket: None,
            packet_size: None,
            streaming_remotely: default_streaming_remotely(),
            keep_awake: true,
            swap_gamepad_buttons: false,
            audio_on_host: false,
            game_optimization: true,
            vsync: true,
            frame_pacing: false,
            multi_controller: true,
            mute_on_focus_loss: false,
            background_gamepad: false,
            quit_after: false,
            capture_system_keys: default_capture_system_keys(),
            cursor_scale_percent: default_cursor_scale(),
            key_map: None,
            app_name: None,
            session_id: None,
            host_pin: None,
            https_port: None,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum CliAction {
    Help,
    Version,
    ProbeCodecs,
    AccessInit,
    AccessSign {
        host_pin: String,
        nonce: String,
        stream_pin: String,
    },
    AccessAuthorize {
        target: String,
        request_approval: bool,
        host_pin: Option<String>,
    },
    ListApps {
        target: String,
        host_pin: Option<String>,
    },
    QuitApp {
        target: String,
        host_pin: Option<String>,
    },
    PairHost {
        target: String,
        pin: Option<String>,
    },
    StreamLaunch(Box<PlayerConfig>),
    RunDirect(Box<PlayerConfig>),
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

fn parse_resolution_str(val: &str) -> Result<(u32, u32), String> {
    let lower = val.trim().to_ascii_lowercase();
    if let Some((w, h)) = lower.split_once('x') {
        let width = w
            .parse::<u32>()
            .map_err(|_| format!("invalid resolution width in '{val}'"))?;
        let height = h
            .parse::<u32>()
            .map_err(|_| format!("invalid resolution height in '{val}'"))?;
        return Ok((width, height));
    }
    match lower.as_str() {
        "720p" => Ok((1280, 720)),
        "1080p" => Ok((1920, 1080)),
        "1440p" | "2k" => Ok((2560, 1440)),
        "2160p" | "4k" => Ok((3840, 2160)),
        _ => Err(format!("invalid --resolution '{val}', expected WxH")),
    }
}

fn parse_audio_config_channels(val: &str) -> u8 {
    match val.trim().to_ascii_lowercase().as_str() {
        "5.1-surround" | "5.1" | "6" => 6,
        "7.1-surround" | "7.1" | "8" => 8,
        _ => 2,
    }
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
        let mut cfg: PlayerConfig = serde_json::from_slice(bytes)
            .map_err(|e| format!("invalid player JSON config: {e}"))?;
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
            return Err("missing target host / --endpoint".to_string());
        }
        if self.width == 0 || self.height == 0 || self.width > 7680 || self.height > 4320 {
            return Err(format!("invalid stream dimensions {}x{}", self.width, self.height));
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
            for env_name in ["PIULINK_STREAM_IPC", "PIULINK_PLAYER_IPC_SOCKET"] {
                if let Ok(env_sock) = std::env::var(env_name) {
                    if !env_sock.trim().is_empty() {
                        self.ipc_socket = Some(PathBuf::from(env_sock.trim()));
                        break;
                    }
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
        match self.content_adaptive_explicit {
            Some(explicit) => {
                self.content_adaptive = explicit;
            }
            None if !self.content_adaptive => {
                if let Ok(env_adapt) = std::env::var("PIULINK_CONTENT_ADAPTIVE") {
                    let v = env_adapt.trim().to_ascii_lowercase();
                    if matches!(v.as_str(), "1" | "true" | "yes" | "on") {
                        self.content_adaptive = true;
                    }
                }
            }
            None => {}
        }
        let normalized_capture_keys = self.capture_system_keys.trim().to_ascii_lowercase();
        self.capture_system_keys = match normalized_capture_keys.as_str() {
            "fullscreen" | "always" | "never" => normalized_capture_keys,
            _ => default_capture_system_keys(),
        };
        self.key_map = self
            .key_map
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                std::env::var("PIULINK_KEY_MAP")
                    .ok()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            });
        Ok(())
    }

    pub fn target_host(&self) -> String {
        let raw = self
            .peer_address
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.endpoint)
            .trim();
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
        let caps = crate::native::probe_native_capabilities();
        self.supported_video_formats_with_av1(caps.av1_hw)
    }

    pub fn supported_video_formats_with_av1(&self, av1_hw: bool) -> u32 {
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
            "av1" if av1_hw => {
                let mut m = VIDEO_FORMAT_AV1_MAIN8;
                if self.hdr {
                    m |= VIDEO_FORMAT_AV1_MAIN10;
                }
                m
            }
            "av1" => {
                eprintln!(
                    "PiuLinkStream: AV1 hardware decode is not supported on this Mac; falling back to HEVC/H.264"
                );
                let mut m = VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265;
                if self.hdr {
                    m |= VIDEO_FORMAT_H265_MAIN10;
                }
                m
            }
            _ => {
                // Default auto to H.265/H.264 for rock-solid VideoToolbox hardware decode;
                // users can still explicitly select "av1" on Macs with AV1 hardware decode.
                let mut m = VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265;
                if self.hdr {
                    m |= VIDEO_FORMAT_H265_MAIN10;
                }
                m
            }
        };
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
            .unwrap_or_else(|| {
                if let Some(app) = &self.app_name {
                    format!("PiuLink — {app} ({})", self.target_host())
                } else {
                    format!("PiuLink — {}", self.target_host())
                }
            })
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

    match args[0].as_str() {
        "-h" | "--help" | "help" => return Ok(CliAction::Help),
        "-V" | "--version" | "-v" => return Ok(CliAction::Version),
        "--probe-codecs" => return Ok(CliAction::ProbeCodecs),
        "--piulink-access-init" => return Ok(CliAction::AccessInit),
        "--piulink-access-sign" => {
            if args.len() < 4 {
                return Err("--piulink-access-sign requires <host_pin> <nonce> <stream_pin>".into());
            }
            return Ok(CliAction::AccessSign {
                host_pin: args[1].clone(),
                nonce: args[2].clone(),
                stream_pin: args[3].clone(),
            });
        }
        "--piulink-access-authorize" => {
            let mut target = None;
            let mut request_approval = false;
            let mut host_pin = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--request-approval" => request_approval = true,
                    "--host-pin" => {
                        i += 1;
                        host_pin = Some(
                            args.get(i)
                                .ok_or("--host-pin requires a 64-char SHA-256 hex fingerprint")?
                                .clone(),
                        );
                    }
                    other if !other.starts_with('-') && target.is_none() => {
                        target = Some(other.to_string());
                    }
                    other => return Err(format!("unknown --piulink-access-authorize argument: {other}")),
                }
                i += 1;
            }
            let target = target.ok_or("--piulink-access-authorize requires <host[:port]>")?;
            return Ok(CliAction::AccessAuthorize {
                target,
                request_approval,
                host_pin,
            });
        }
        "list" => {
            let mut target = None;
            let mut host_pin = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--host-pin" => {
                        i += 1;
                        host_pin = Some(
                            args.get(i)
                                .ok_or("--host-pin requires a 64-char SHA-256 hex fingerprint")?
                                .clone(),
                        );
                    }
                    other if !other.starts_with('-') && target.is_none() => {
                        target = Some(other.to_string());
                    }
                    other => return Err(format!("unknown list argument: {other}")),
                }
                i += 1;
            }
            let target = target.ok_or("list requires <host[:port]>")?;
            return Ok(CliAction::ListApps { target, host_pin });
        }
        "quit" => {
            let mut target = None;
            let mut host_pin = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--host-pin" => {
                        i += 1;
                        host_pin = Some(
                            args.get(i)
                                .ok_or("--host-pin requires a 64-char SHA-256 hex fingerprint")?
                                .clone(),
                        );
                    }
                    other if !other.starts_with('-') && target.is_none() => {
                        target = Some(other.to_string());
                    }
                    other => return Err(format!("unknown quit argument: {other}")),
                }
                i += 1;
            }
            let target = target.ok_or("quit requires <host[:port]>")?;
            return Ok(CliAction::QuitApp { target, host_pin });
        }
        "pair" => {
            let mut target = None;
            let mut pin = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--pin" => {
                        i += 1;
                        pin = Some(args.get(i).ok_or("--pin requires a value")?.clone());
                    }
                    other if !other.starts_with('-') && target.is_none() => {
                        target = Some(other.to_string());
                    }
                    _ => {}
                }
                i += 1;
            }
            let target = target.ok_or("pair requires <host[:port]>")?;
            return Ok(CliAction::PairHost { target, pin });
        }
        "stream" => {
            return parse_stream_subcommand(&args[1..]);
        }
        _ => {}
    }

    parse_direct_flags(args)
}

fn parse_stream_subcommand(args: &[String]) -> Result<CliAction, String> {
    let mut cfg = PlayerConfig::default();
    let mut positionals: Vec<String> = Vec::new();
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" | "-v" => return Ok(CliAction::Version),
            "--resolution" => {
                i += 1;
                let val = args.get(i).ok_or("--resolution requires WxH")?;
                let (w, h) = parse_resolution_str(val)?;
                cfg.width = w;
                cfg.height = h;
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
            "--display-mode" => {
                i += 1;
                cfg.display_mode = args
                    .get(i)
                    .ok_or("--display-mode requires a value")?
                    .clone();
            }
            "--video-codec" | "--codec" => {
                i += 1;
                cfg.codec = args
                    .get(i)
                    .ok_or("--video-codec requires a value")?
                    .clone();
            }
            "--audio-config" => {
                i += 1;
                let val = args.get(i).ok_or("--audio-config requires a value")?;
                cfg.audio_channels = parse_audio_config_channels(val);
            }
            "--cursor-scale" => {
                i += 1;
                cfg.cursor_scale_percent = args.get(i).ok_or("--cursor-scale requires a percentage")?
                    .parse::<i32>().map_err(|_| "invalid --cursor-scale")?.clamp(1, 200);
            }
            "--capture-system-keys" => {
                i += 1;
                cfg.capture_system_keys = args
                    .get(i)
                    .ok_or("--capture-system-keys requires never|fullscreen|always")?
                    .clone();
            }
            "--key-map" => {
                i += 1;
                cfg.key_map = Some(
                    args.get(i)
                        .ok_or("--key-map requires a key mapping spec")?
                        .clone(),
                );
            }
            "--keep-awake" => cfg.keep_awake = true,
            "--no-keep-awake" => cfg.keep_awake = false,
            "--hdr" => cfg.hdr = true,
            "--no-hdr" => cfg.hdr = false,
            "--yuv444" => cfg.enable_yuv444 = true,
            "--no-yuv444" => cfg.enable_yuv444 = false,
            "--absolute-mouse" | "--desktop-mouse" => cfg.desktop_mouse_mode = true,
            "--no-absolute-mouse" | "--relative-mouse" => cfg.desktop_mouse_mode = false,
            "--performance-overlay" | "--stats-overlay" => cfg.show_performance_overlay = true,
            "--no-performance-overlay" => cfg.show_performance_overlay = false,
            "--swap-gamepad-buttons" => cfg.swap_gamepad_buttons = true,
            "--no-swap-gamepad-buttons" => cfg.swap_gamepad_buttons = false,
            "--audio-on-host" => cfg.audio_on_host = true,
            "--no-audio-on-host" => cfg.audio_on_host = false,
            "--headless" => cfg.headless = true,
            "--headless-frames" => {
                i += 1;
                cfg.headless_frames = Some(
                    args.get(i)
                        .ok_or("--headless-frames requires a count")?
                        .parse()
                        .map_err(|_| "--headless-frames must be an integer")?,
                );
                cfg.headless = true;
            }
            "--json-stats" => cfg.json_stats = true,
            "--ipc-socket" => {
                i += 1;
                cfg.ipc_socket = Some(PathBuf::from(
                    args.get(i).ok_or("--ipc-socket requires a path")?,
                ));
            }
            "--content-adaptive" => {
                cfg.content_adaptive = true;
                cfg.content_adaptive_explicit = Some(true);
            }
            "--no-content-adaptive" => {
                cfg.content_adaptive = false;
                cfg.content_adaptive_explicit = Some(false);
            }
            "--game-optimization" => cfg.game_optimization = true,
            "--no-game-optimization" => cfg.game_optimization = false,
            "--vsync" => cfg.vsync = true,
            "--no-vsync" => cfg.vsync = false,
            "--frame-pacing" => cfg.frame_pacing = true,
            "--no-frame-pacing" => cfg.frame_pacing = false,
            "--multi-controller" => cfg.multi_controller = true,
            "--no-multi-controller" => cfg.multi_controller = false,
            "--mute-on-focus-loss" => cfg.mute_on_focus_loss = true,
            "--no-mute-on-focus-loss" => cfg.mute_on_focus_loss = false,
            "--background-gamepad" => cfg.background_gamepad = true,
            "--no-background-gamepad" => cfg.background_gamepad = false,
            "--quit-after" => cfg.quit_after = true,
            "--no-quit-after" => cfg.quit_after = false,
            "--host-pin" => {
                i += 1;
                cfg.host_pin = Some(
                    args.get(i)
                        .ok_or("--host-pin requires a 64-char SHA-256 hex fingerprint")?
                        .clone(),
                );
            }
            "--https-port" => {
                i += 1;
                cfg.https_port = Some(
                    args.get(i)
                        .ok_or("--https-port requires a port")?
                        .parse()
                        .map_err(|_| "--https-port must be an integer")?,
                );
            }
            other if !other.starts_with('-') => {
                positionals.push(other.to_string());
            }
            other => {
                // Ignore unknown Moonlight-only flags to stay forward-compatible
                eprintln!("PiuLinkStream: ignoring unrecognized stream flag {other}");
            }
        }
        i += 1;
    }

    if positionals.is_empty() {
        return Err("stream requires <host[:port]> <app>".into());
    }
    cfg.endpoint = positionals[0].clone();
    cfg.app_name = positionals.get(1).cloned().or_else(|| Some("Desktop".into()));
    cfg.normalize_and_validate()?;
    Ok(CliAction::StreamLaunch(Box::new(cfg)))
}

fn parse_direct_flags(args: &[String]) -> Result<CliAction, String> {
    let mut use_stdin = false;
    let mut cfg = PlayerConfig::default();
    let mut has_endpoint_override = false;
    let mut cli_timeout_secs: Option<u64> = None;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" | "-v" => return Ok(CliAction::Version),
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
            "--content-adaptive" => {
                cfg.content_adaptive = true;
                cfg.content_adaptive_explicit = Some(true);
            }
            "--no-content-adaptive" => {
                cfg.content_adaptive = false;
                cfg.content_adaptive_explicit = Some(false);
            }
            "--game-optimization" => cfg.game_optimization = true,
            "--no-game-optimization" => cfg.game_optimization = false,
            "--vsync" => cfg.vsync = true,
            "--no-vsync" => cfg.vsync = false,
            "--frame-pacing" => cfg.frame_pacing = true,
            "--no-frame-pacing" => cfg.frame_pacing = false,
            "--multi-controller" => cfg.multi_controller = true,
            "--no-multi-controller" => cfg.multi_controller = false,
            "--mute-on-focus-loss" => cfg.mute_on_focus_loss = true,
            "--no-mute-on-focus-loss" => cfg.mute_on_focus_loss = false,
            "--background-gamepad" => cfg.background_gamepad = true,
            "--no-background-gamepad" => cfg.background_gamepad = false,
            "--quit-after" => cfg.quit_after = true,
            "--no-quit-after" => cfg.quit_after = false,
            "--host-pin" => {
                i += 1;
                cfg.host_pin = Some(
                    args.get(i)
                        .ok_or("--host-pin requires a 64-char SHA-256 hex fingerprint")?
                        .clone(),
                );
            }
            "--https-port" => {
                i += 1;
                cfg.https_port = Some(
                    args.get(i)
                        .ok_or("--https-port requires a port")?
                        .parse()
                        .map_err(|_| "--https-port must be an integer")?,
                );
            }
            "--cursor-scale" => {
                i += 1;
                cfg.cursor_scale_percent = args.get(i).ok_or("--cursor-scale requires a percentage")?
                    .parse::<i32>().map_err(|_| "invalid --cursor-scale")?.clamp(1, 200);
            }
            "--capture-system-keys" => {
                i += 1;
                cfg.capture_system_keys = args
                    .get(i)
                    .ok_or("--capture-system-keys requires never|fullscreen|always")?
                    .clone();
            }
            "--key-map" => {
                i += 1;
                cfg.key_map = Some(
                    args.get(i)
                        .ok_or("--key-map requires a key mapping spec")?
                        .clone(),
                );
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
            other => return Err(format!("unknown argument: {other}")),
        }
        i += 1;
    }

    if use_stdin {
        let mut stdin_cfg = PlayerConfig::read_from_stdin()?;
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
        if let Some(km) = cfg.key_map {
            stdin_cfg.key_map = Some(km);
        }
        if has_endpoint_override {
            stdin_cfg.endpoint = cfg.endpoint;
        }
        stdin_cfg.normalize_and_validate()?;
        return Ok(CliAction::RunDirect(Box::new(stdin_cfg)));
    }

    cfg.normalize_and_validate()?;
    Ok(CliAction::RunDirect(Box::new(cfg)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_piulink_mac_stream_invocation() {
        let args: Vec<String> = [
            "stream",
            "--resolution",
            "2560x1440",
            "--fps",
            "120",
            "--bitrate",
            "35000",
            "--display-mode",
            "fullscreen",
            "--video-codec",
            "hevc",
            "--audio-config",
            "5.1-surround",
            "--keep-awake",
            "--game-optimization",
            "--vsync",
            "--no-frame-pacing",
            "--multi-controller",
            "--no-audio-on-host",
            "--no-mute-on-focus-loss",
            "--no-background-gamepad",
            "--swap-gamepad-buttons",
            "--yuv444",
            "--capture-system-keys",
            "fullscreen",
            "--key-map",
            "91=162,162=91,20=162",
            "--no-performance-overlay",
            "--hdr",
            "--absolute-mouse",
            "192.168.1.30:47989",
            "Desktop",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();

        let CliAction::StreamLaunch(cfg) = parse_cli_args(&args).expect("parse") else {
            panic!("expected StreamLaunch");
        };
        assert_eq!(cfg.target_host(), "192.168.1.30");
        assert_eq!(cfg.app_name.as_deref(), Some("Desktop"));
        assert_eq!(cfg.width, 2560);
        assert_eq!(cfg.height, 1440);
        assert_eq!(cfg.fps, 120);
        assert_eq!(cfg.bitrate_kbps, 35000);
        assert_eq!(cfg.audio_channels, 6);
        assert!(cfg.is_fullscreen());
        assert!(cfg.hdr);
        assert!(cfg.enable_yuv444);
        assert!(cfg.swap_gamepad_buttons);
        assert!(cfg.desktop_mouse_mode);
        assert!(cfg.game_optimization);
        assert!(cfg.vsync);
        assert!(!cfg.frame_pacing);
        assert!(cfg.multi_controller);
        assert!(!cfg.audio_on_host);
        assert!(!cfg.mute_on_focus_loss);
        assert!(!cfg.background_gamepad);
        assert_eq!(cfg.capture_system_keys, "fullscreen");
        assert_eq!(cfg.key_map.as_deref(), Some("91=162,162=91,20=162"));
    }

    #[test]
    fn parses_subcommands_and_access_flags() {
        assert_eq!(
            parse_cli_args(&["--help".into()]).unwrap(),
            CliAction::Help
        );
        assert_eq!(
            parse_cli_args(&["-v".into()]).unwrap(),
            CliAction::Version
        );
        assert_eq!(
            parse_cli_args(&["--piulink-access-init".into()]).unwrap(),
            CliAction::AccessInit
        );
        assert_eq!(
            parse_cli_args(&["list".into(), "192.168.1.30:47989".into()]).unwrap(),
            CliAction::ListApps {
                target: "192.168.1.30:47989".into(),
                host_pin: None,
            }
        );
        let pin = "A".repeat(64);
        assert_eq!(
            parse_cli_args(&[
                "list".into(),
                "127.0.0.1:48989".into(),
                "--host-pin".into(),
                pin.clone(),
            ])
            .unwrap(),
            CliAction::ListApps {
                target: "127.0.0.1:48989".into(),
                host_pin: Some(pin.clone()),
            }
        );
        assert_eq!(
            parse_cli_args(&[
                "quit".into(),
                "127.0.0.1:48989".into(),
                "--host-pin".into(),
                pin.clone(),
            ])
            .unwrap(),
            CliAction::QuitApp {
                target: "127.0.0.1:48989".into(),
                host_pin: Some(pin.clone()),
            }
        );
        assert_eq!(
            parse_cli_args(&[
                "--piulink-access-authorize".into(),
                "127.0.0.1:48011".into(),
                "--request-approval".into(),
                "--host-pin".into(),
                pin.clone(),
            ])
            .unwrap(),
            CliAction::AccessAuthorize {
                target: "127.0.0.1:48011".into(),
                request_approval: true,
                host_pin: Some(pin),
            }
        );
        assert_eq!(
            parse_cli_args(&["pair".into(), "192.168.1.30".into(), "--pin".into(), "1234".into()]).unwrap(),
            CliAction::PairHost {
                target: "192.168.1.30".into(),
                pin: Some("1234".into()),
            }
        );
    }

    #[test]
    fn av1_codec_respects_hardware_capability_and_falls_back() {
        let mut cfg = PlayerConfig::default();
        cfg.codec = "av1".into();
        cfg.hdr = true;
        cfg.enable_yuv444 = true;

        let with_hw = cfg.supported_video_formats_with_av1(true);
        assert_ne!(with_hw & VIDEO_FORMAT_AV1_MAIN8, 0);
        assert_ne!(with_hw & VIDEO_FORMAT_AV1_MAIN10, 0);
        assert_ne!(with_hw & VIDEO_FORMAT_AV1_HIGH8_444, 0);
        assert_ne!(with_hw & VIDEO_FORMAT_AV1_HIGH10_444, 0);
        assert_eq!(with_hw & (VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265), 0);

        let without_hw = cfg.supported_video_formats_with_av1(false);
        assert_eq!(without_hw & 0xF000, 0);
        assert_ne!(without_hw & VIDEO_FORMAT_H265, 0);
        assert_ne!(without_hw & VIDEO_FORMAT_H265_MAIN10, 0);
        assert_ne!(without_hw & VIDEO_FORMAT_H264, 0);
    }

    #[test]
    fn codec_normalization_handles_ui_dotted_and_spaced_variants() {
        for raw in ["H.264", "h.264", "h264", "H-264", "H 264", "h_264", "AVC", " avc "] {
            let mut cfg = PlayerConfig::default();
            cfg.codec = raw.into();
            let mask = cfg.supported_video_formats_with_av1(true);
            assert_eq!(
                mask, VIDEO_FORMAT_H264,
                "expected strict H.264 mask for codec '{raw}', got {mask:#x}"
            );
        }
        for raw in ["H.265", "h.265", "h265", "H-265", "H 265", "h_265", "HEVC", " hevc "] {
            let mut cfg = PlayerConfig::default();
            cfg.codec = raw.into();
            assert_eq!(
                cfg.supported_video_formats_with_av1(true),
                VIDEO_FORMAT_H265,
                "expected HEVC mask for codec '{raw}'"
            );
            cfg.hdr = true;
            assert_eq!(
                cfg.supported_video_formats_with_av1(true),
                VIDEO_FORMAT_H265 | VIDEO_FORMAT_H265_MAIN10,
                "expected HEVC+HDR mask for codec '{raw}'"
            );
        }
        for raw in ["AV1", "av1", "av-1", "av_1", "av 1"] {
            let mut cfg = PlayerConfig::default();
            cfg.codec = raw.into();
            assert_eq!(
                cfg.supported_video_formats_with_av1(true),
                VIDEO_FORMAT_AV1_MAIN8,
                "expected AV1 mask for codec '{raw}'"
            );
        }
    }
}
