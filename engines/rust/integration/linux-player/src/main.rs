use piulink_client_app::key_mapping::KeyMappingTable;
use piulink_client_engine::{
    platform::register_platform_bridge,
    session::{self, StartParams},
};
use piulink_linux_player::{
    audio::probe_pulse_audio,
    bridge::{is_retryable_error, is_retryable_termination, LinuxPlatformBridge},
    config::{parse_cli_args, CliAction, PlayerConfig},
    ffmpeg::{probe_ffmpeg, DecodedFrame},
    ipc::{DisplayTabInfo, IpcBridge, IpcCommand, TelemetryMessage},
    keymap::{
        encode_moonlight_key, remap_key_event, PlayerHotkey, BUTTON_ACTION_PRESS,
        BUTTON_ACTION_RELEASE, BUTTON_LEFT, KEY_ACTION_DOWN, KEY_ACTION_UP, KEY_PREFIX,
        MODIFIER_ALT, MODIFIER_CTRL, MODIFIER_META, MODIFIER_SHIFT,
    },
    x11::{probe_x11, WindowEvent, X11Window},
    yuv::{
        docked_top_bar_height, draw_multi_display_bar_overlay, draw_stats_banner_with_top_offset,
        draw_toast_pill, hit_test_multi_display_bar, is_in_multi_display_bar_hot_zone,
        is_in_visible_multi_display_bar_overlay, normalize_pointer_to_zoomed_viewport, scale_bgrx_bilinear_with_top_bar_and_zoom,
        stats_banner_top_offset, FloatingBarAction, ViewportZoom,
    },
};
use serde::Serialize;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");

static SIGNAL_STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn handle_termination_signal(_sig: libc::c_int) {
    SIGNAL_STOP_REQUESTED.store(true, Ordering::Relaxed);
}

#[cfg(unix)]
fn install_termination_signal_handlers() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = handle_termination_signal as *const () as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = 0;
        let _ = libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
        let _ = libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
    }
}

#[cfg(not(unix))]
fn install_termination_signal_handlers() {}

enum StartupOutcome {
    Code(i32),
    SignalInterrupted,
    TimedOut { stuck_in_io: bool },
}

fn run_start_connection_bounded(
    params: StartParams,
    headless_deadline: Option<Instant>,
    stop_flag: &AtomicBool,
    stop_fn: impl Fn(),
) -> StartupOutcome {
    let (tx, rx) = mpsc::channel::<i32>();
    thread::spawn(move || {
        let rc = session::start_connection(params);
        let _ = tx.send(rc);
    });

    loop {
        if stop_flag.load(Ordering::Acquire) {
            stop_fn();
            let _ = rx.recv_timeout(Duration::from_millis(300));
            return StartupOutcome::SignalInterrupted;
        }
        if let Some(deadline) = headless_deadline {
            let now = Instant::now();
            if now >= deadline {
                stop_fn();
                let joined = rx.recv_timeout(Duration::from_millis(180)).is_ok();
                return StartupOutcome::TimedOut {
                    stuck_in_io: !joined,
                };
            }
            let wait = (deadline - now).min(Duration::from_millis(25));
            match rx.recv_timeout(wait) {
                Ok(rc) => return StartupOutcome::Code(rc),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return StartupOutcome::Code(-1),
            }
        } else {
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(rc) => return StartupOutcome::Code(rc),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return StartupOutcome::Code(-1),
            }
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProbeSummary {
    version: &'static str,
    ffmpeg: piulink_linux_player::ffmpeg::CodecProbeReport,
    audio: piulink_linux_player::audio::AudioProbeReport,
    x11: piulink_linux_player::x11::X11ProbeReport,
}

fn print_help() {
    println!(
        "PiuLink Linux Streaming Player {VERSION} (Pure Rust · Zero C -dev headers)\n\
         \n\
         Usage:\n\
           piulink-linux-player --endpoint <host[:port]> [OPTIONS]\n\
           piulink-linux-player --stdin-config [OVERRIDES]\n\
           piulink-linux-player --probe-codecs\n\
         \n\
         Options:\n\
           --endpoint <host[:port]>   Target host IP/hostname\n\
           --peer-address <addr>      Verified media peer override\n\
           --rtsp-url <url>           RTSP session URL (e.g. rtsp://127.0.0.1:48010)\n\
           --ri-key <32-hex>          16-byte AES key in hex\n\
           --ri-key-id <u32>          AES key ID\n\
           --width <px>               Stream width (default: 1280)\n\
           --height <px>              Stream height (default: 720)\n\
           --fps <n>                  Target FPS (default: 60)\n\
           --bitrate <kbps>           Target bitrate in kbps (default: 15000)\n\
           --codec <auto|h264|hevc|av1> Preferred codec (default: auto)\n\
           --audio-channels <2|6|8>   Audio channels (default: 2)\n\
           --app-version <ver>        Host app version string (default: 7.1.431.-1)\n\
           --display-mode <mode>      windowed | fullscreen | borderless\n\
           --title <text>             Window title\n\
           --desktop-mouse            Absolute desktop cursor mode (default)\n\
           --relative-mouse           Relative captured mouse mode\n\
           --hdr                      Enable 10-bit HDR codec negotiation\n\
           --yuv444                   Enable 4:4:4 chroma negotiation\n\
           --stats-overlay            Show live FPS/RTT HUD overlay\n\
           --headless                 Run without opening an X11 window\n\
           --headless-frames <N>      Headless mode: exit 0 after decoding N frames\n\
           --timeout-secs <S>         Max runtime in headless mode (default: 15)\n\
           --json-stats               Print structured JSON session stats on exit\n\
           --ipc-socket <path>        Unix socket for client telemetry/control IPC\n\
           --key-map <spec>           Hardware key remap spec (e.g. 162=91,91=162)\n\
           --cursor-scale <1..200>    Local mouse cursor scale percent (default: 100)\n\
           --stdin-config             Read single-line camelCase JSON config from stdin\n\
           --probe-codecs             Probe dynamic FFmpeg/PulseAudio/X11 availability\n\
           -V, --version              Print version\n\
           -h, --help                 Show this help\n\
         \n\
         Hotkeys (GUI mode):\n\
           F11 / Ctrl+Alt+Shift+F     Toggle fullscreen\n\
           Ctrl+Alt+Shift+Q           Quit stream\n\
           Ctrl+Alt+Shift+S           Toggle stats HUD overlay\n\
           Ctrl+Alt+Shift+Z           Toggle relative mouse capture\n\
           Ctrl+Alt+Shift+= / - / 0   Viewport zoom in / out / reset 100%\n\
           Ctrl+Alt+Shift+1..9        Switch remote display 1..9"
    );
}

fn current_rtt_ms() -> i32 {
    let packed = session::estimated_rtt_info();
    if packed < 0 || packed as u64 == u64::MAX {
        0
    } else {
        ((packed as u64) >> 32) as i32
    }
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    trimmed
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

fn is_virtual_overlay_host(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    match trimmed.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => {
            let octets = v4.octets();
            (octets[0] == 100 && (octets[1] & 0xC0) == 64)
                || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19))
        }
        _ => false,
    }
}

fn resolve_packet_size(cfg: &PlayerConfig) -> i32 {
    let target = cfg.target_host();
    if is_loopback_host(&target) {
        return cfg.packet_size.map_or(1024, |ps| ps.clamp(256, 1024));
    }
    if let Some(ps) = cfg.packet_size {
        return ps;
    }
    if cfg.streaming_remotely != 0 || is_virtual_overlay_host(&target) {
        1024
    } else {
        1392
    }
}

fn build_start_params(cfg: &PlayerConfig) -> StartParams {
    StartParams {
        address: cfg.target_host(),
        app_version: cfg
            .app_version
            .clone()
            .unwrap_or_else(|| "7.1.431.-1".to_string()),
        rtsp_session_url: cfg.rtsp_url.clone(),
        server_codec_modes: cfg.server_codec_modes.unwrap_or(0),
        width: cfg.width as i32,
        height: cfg.height as i32,
        fps: cfg.fps as i32,
        bitrate_kbps: cfg.bitrate_kbps as i32,
        packet_size: resolve_packet_size(cfg),
        streaming_remotely: cfg.streaming_remotely,
        audio_configuration: cfg.audio_configuration(),
        supported_video_formats: cfg.supported_video_formats(),
        client_refresh_rate_x100: i32::from(cfg.fps) * 100,
        ri_aes_key: cfg.ri_key,
        ri_key_id: cfg.ri_key_id,
        video_capabilities: 0x01, // direct submit
        color_space: if cfg.hdr { 2 } else { 1 }, // Rec.2020 when HDR, else Rec.709
        color_range: i32::from(!cfg.hdr && cfg.color_range.trim().eq_ignore_ascii_case("full")),
    }
}

fn send_key_chord(vk: u16, modifiers: u8) {
    let mut mod_keys: Vec<(u8, u8)> = Vec::new();
    if modifiers & MODIFIER_CTRL != 0 {
        mod_keys.push((0xA2, MODIFIER_CTRL)); // VK_LCONTROL
    }
    if modifiers & MODIFIER_ALT != 0 {
        mod_keys.push((0xA4, MODIFIER_ALT)); // VK_LMENU
    }
    if modifiers & MODIFIER_SHIFT != 0 {
        mod_keys.push((0xA0, MODIFIER_SHIFT)); // VK_LSHIFT
    }
    if modifiers & MODIFIER_META != 0 {
        mod_keys.push((0x5B, MODIFIER_META)); // VK_LWIN
    }

    let mut active_mods = 0u8;
    for &(mod_vk, bit) in &mod_keys {
        active_mods |= bit;
        session::send_keyboard_input(
            encode_moonlight_key(mod_vk),
            KEY_ACTION_DOWN,
            active_mods as i8,
            0,
        );
    }

    let key_code = if vk < KEY_PREFIX {
        (KEY_PREFIX | (vk & 0x00FF)) as i16
    } else {
        vk as i16
    };
    session::send_keyboard_input(key_code, KEY_ACTION_DOWN, modifiers as i8, 0);
    session::send_keyboard_input(key_code, KEY_ACTION_UP, modifiers as i8, 0);

    for &(mod_vk, bit) in mod_keys.iter().rev() {
        active_mods &= !bit;
        session::send_keyboard_input(
            encode_moonlight_key(mod_vk),
            KEY_ACTION_UP,
            active_mods as i8,
            0,
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FramePacingMode {
    LowestLatency,
    Balanced,
    SmoothestVideo,
}

fn parse_frame_pacing_mode(raw: &str) -> FramePacingMode {
    match raw.trim().to_ascii_lowercase().as_str() {
        "lowest_latency" | "lowest-latency" | "lowestlatency" => FramePacingMode::LowestLatency,
        "smoothest_video" | "smoothest-video" | "smoothestvideo" => FramePacingMode::SmoothestVideo,
        _ => FramePacingMode::Balanced,
    }
}

fn idle_sleep_us(mode: FramePacingMode, fps: u16) -> u64 {
    let frame_us = 1_000_000u64 / u64::from(fps.max(1));
    match mode {
        FramePacingMode::LowestLatency => (frame_us / 8).clamp(250, 1_000),
        FramePacingMode::Balanced => (frame_us / 4).clamp(500, 2_000),
        FramePacingMode::SmoothestVideo => (frame_us / 2).clamp(1_000, 4_000),
    }
}

const PENDING_DISPLAY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingDisplaySwitch {
    target_index: i32,
    request_id: Option<String>,
    started_at: Instant,
}

impl PendingDisplaySwitch {
    fn new(target_index: i32, started_at: Instant) -> Self {
        Self {
            target_index,
            request_id: None,
            started_at,
        }
    }

    fn is_timed_out(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started_at) >= PENDING_DISPLAY_TIMEOUT
    }

    fn matches_error(
        &self,
        err_display_index: Option<i32>,
        err_request_id: Option<&str>,
    ) -> bool {
        if err_display_index.is_none() && err_request_id.is_none() {
            return false;
        }
        if let Some(err_req) = err_request_id {
            if self.request_id.as_deref() != Some(err_req) {
                return false;
            }
        }
        if let Some(err_idx) = err_display_index {
            if err_idx != self.target_index {
                return false;
            }
        }
        true
    }
}

fn format_zoom_toast(zoom: ViewportZoom) -> String {
    if zoom.is_zoomed() {
        format!("ZOOM: {} (CTRL+ALT+SHIFT+0 TO RESET)", zoom.label())
    } else {
        "ZOOM: 100% (RESET)".to_string()
    }
}

#[derive(Clone, Copy, Debug)]
struct BarHitContext<'a> {
    win_w: usize,
    win_h: usize,
    is_fullscreen: bool,
    pointer_grabbed: bool,
    show_guide: bool,
    effective_top_bar_height: usize,
    remote_displays: &'a [DisplayTabInfo],
    pending_display: Option<i32>,
    view_only: bool,
}

fn build_bar_hit_ctx<'a>(
    win: &X11Window,
    show_guide: bool,
    remote_displays: &'a [DisplayTabInfo],
    pending_display: Option<i32>,
    view_only: bool,
) -> BarHitContext<'a> {
    let (win_w, win_h) = win.size();
    BarHitContext {
        win_w,
        win_h,
        is_fullscreen: win.is_fullscreen(),
        pointer_grabbed: win.is_pointer_grabbed(),
        show_guide,
        effective_top_bar_height: win.effective_top_bar_height(),
        remote_displays,
        pending_display,
        view_only,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MouseButtonOutcome {
    Local(Option<FloatingBarAction>),
    Remote {
        button: i8,
        action: i8,
        send_position: bool,
    },
    Ignored,
}

#[derive(Default)]
struct LocalPointerBarState {
    bar_hovered: bool,
    hovered_action: Option<FloatingBarAction>,
    last_pointer_pos: Option<(i32, i32)>,
    locally_consumed_buttons: std::collections::HashSet<i8>,
    held_mouse_buttons: std::collections::HashSet<i8>,
}

impl LocalPointerBarState {
    fn show_bar(&self, pointer_grabbed: bool, show_guide: bool) -> bool {
        !pointer_grabbed && (show_guide || self.bar_hovered)
    }

    fn clear_local_presses(&mut self) {
        self.locally_consumed_buttons.clear();
    }

    fn drain_held_buttons(&mut self) -> Vec<i8> {
        self.held_mouse_buttons.drain().collect()
    }

    fn on_focus_out(&mut self) -> Vec<i8> {
        self.locally_consumed_buttons.clear();
        self.bar_hovered = false;
        self.hovered_action = None;
        self.drain_held_buttons()
    }

    fn refresh_hover_at(&mut self, ctx: &BarHitContext<'_>, x: i32, y: i32) -> bool {
        self.last_pointer_pos = Some((x, y));
        if ctx.pointer_grabbed {
            self.bar_hovered = false;
            self.hovered_action = None;
            return false;
        }
        let currently_shown = self.show_bar(ctx.pointer_grabbed, ctx.show_guide);
        self.bar_hovered = is_in_multi_display_bar_hot_zone(
            ctx.win_w,
            ctx.win_h,
            x,
            y,
            currently_shown,
            ctx.is_fullscreen,
            ctx.show_guide,
            ctx.remote_displays,
        );
        let active_bar = self.show_bar(ctx.pointer_grabbed, ctx.show_guide);
        self.hovered_action = hit_test_multi_display_bar(
            ctx.win_w,
            ctx.win_h,
            x,
            y,
            ctx.is_fullscreen,
            active_bar,
            ctx.show_guide,
            ctx.remote_displays,
            ctx.pending_display,
        );
        self.bar_hovered
    }

    fn refresh_hover_from_last_pos(&mut self, ctx: &BarHitContext<'_>) {
        if ctx.pointer_grabbed {
            self.bar_hovered = false;
            self.hovered_action = None;
            return;
        }
        if let Some((x, y)) = self.last_pointer_pos {
            self.refresh_hover_at(ctx, x, y);
        } else {
            self.bar_hovered = false;
            self.hovered_action = None;
        }
    }

    fn handle_wheel(&mut self, ctx: &BarHitContext<'_>, x: i32, y: i32) -> bool {
        let over_bar = self.refresh_hover_at(ctx, x, y);
        !ctx.view_only && !over_bar
    }

    fn handle_mouse_button(
        &mut self,
        ctx: &BarHitContext<'_>,
        button: i8,
        action: i8,
        x: i32,
        y: i32,
    ) -> MouseButtonOutcome {
        if !ctx.pointer_grabbed {
            self.last_pointer_pos = Some((x, y));
        }
        let show_bar = self.show_bar(ctx.pointer_grabbed, ctx.show_guide);
        let in_docked_strip = !ctx.pointer_grabbed
            && !ctx.is_fullscreen
            && ctx.remote_displays.len() >= 2
            && y >= 0
            && (y as usize) < ctx.effective_top_bar_height;

        if action == BUTTON_ACTION_PRESS {
            let hit_action = if !ctx.pointer_grabbed {
                hit_test_multi_display_bar(
                    ctx.win_w,
                    ctx.win_h,
                    x,
                    y,
                    ctx.is_fullscreen,
                    show_bar,
                    ctx.show_guide,
                    ctx.remote_displays,
                    ctx.pending_display,
                )
            } else {
                None
            };
            if let Some(act) = hit_action {
                self.locally_consumed_buttons.insert(button);
                return MouseButtonOutcome::Local(if button == BUTTON_LEFT {
                    Some(act)
                } else {
                    None
                });
            }
            let in_visible_overlay = !ctx.pointer_grabbed
                && is_in_visible_multi_display_bar_overlay(
                    ctx.win_w,
                    ctx.win_h,
                    x,
                    y,
                    ctx.is_fullscreen,
                    show_bar,
                    ctx.show_guide,
                    ctx.remote_displays,
                    ctx.pending_display,
                );
            if in_docked_strip || in_visible_overlay {
                self.locally_consumed_buttons.insert(button);
                return MouseButtonOutcome::Local(None);
            }
            self.locally_consumed_buttons.remove(&button);
            if ctx.view_only {
                return MouseButtonOutcome::Ignored;
            }
            self.held_mouse_buttons.insert(button);
            MouseButtonOutcome::Remote {
                button,
                action,
                send_position: !ctx.pointer_grabbed,
            }
        } else {
            if self.held_mouse_buttons.remove(&button) {
                self.locally_consumed_buttons.remove(&button);
                return MouseButtonOutcome::Remote {
                    button,
                    action,
                    send_position: false,
                };
            }
            if self.locally_consumed_buttons.remove(&button) {
                return MouseButtonOutcome::Local(None);
            }
            MouseButtonOutcome::Ignored
        }
    }
}

fn run_session(cfg: PlayerConfig) -> ExitCode {
    SIGNAL_STOP_REQUESTED.store(false, Ordering::Release);
    install_termination_signal_handlers();
    let started = Instant::now();
    let timeout = Duration::from_secs(cfg.timeout_secs.max(1));
    let headless_deadline = cfg.headless.then(|| started + timeout);

    let mut ipc = cfg
        .ipc_socket
        .as_deref()
        .and_then(|p| match IpcBridge::connect(p) {
            Ok(b) => Some(b),
            Err(err) => {
                eprintln!(
                    "piulink-linux-player: warning: failed to connect IPC socket {}: {err}",
                    p.display()
                );
                None
            }
        });

    let mut window = if cfg.headless {
        None
    } else {
        match X11Window::open(
            &cfg.window_title(),
            cfg.width as usize,
            cfg.height as usize,
            cfg.is_fullscreen(),
            cfg.desktop_mouse_mode,
            cfg.capture_system_keys,
        ) {
            Ok(mut win) => {
                win.set_cursor_scale_percent(cfg.cursor_scale_percent);
                Some(win)
            }
            Err(err) => {
                eprintln!("piulink-linux-player: failed to open X11 window: {err}");
                return ExitCode::FAILURE;
            }
        }
    };

    let frame_queue = if cfg.headless {
        None
    } else {
        Some(Arc::new(std::sync::Mutex::new(
            std::collections::VecDeque::<DecodedFrame>::with_capacity(2),
        )))
    };

    let bridge = Arc::new(LinuxPlatformBridge::new(cfg.headless, frame_queue.clone()));
    if !register_platform_bridge(Arc::clone(&bridge) as Arc<dyn piulink_client_engine::platform::ClientPlatformBridge>) {
        eprintln!("piulink-linux-player: failed to register platform bridge");
        return ExitCode::FAILURE;
    }

    if let Some(ref mut ipc_bridge) = ipc {
        ipc_bridge.send_telemetry(&TelemetryMessage {
            protocol_version: 1,
            phase: "connecting".to_string(),
            first_frame: false,
            fps: 0.0,
            decoded_frames: 0,
            audio_packets: 0,
            rtt_ms: 0,
        });
    }

    let codecs = probe_ffmpeg();
    let mut params = build_start_params(&cfg);
    params.supported_video_formats =
        cfg.decodable_video_formats(codecs.h264, codecs.hevc, codecs.av1);
    if params.supported_video_formats == 0 {
        eprintln!("piulink-linux-player: no usable software decoder for {}", cfg.codec);
        return ExitCode::FAILURE;
    }
    let start_rc = match run_start_connection_bounded(
        params,
        headless_deadline,
        &SIGNAL_STOP_REQUESTED,
        session::stop_connection,
    ) {
        StartupOutcome::Code(rc) => rc,
        StartupOutcome::SignalInterrupted => {
            session::stop_connection();
            if cfg.json_stats {
                let snap = bridge.snapshot(0);
                if let Ok(json) = serde_json::to_string_pretty(&snap) {
                    println!("{json}");
                }
            }
            return ExitCode::SUCCESS;
        }
        StartupOutcome::TimedOut { stuck_in_io } => {
            let snap = bridge.snapshot(0);
            if cfg.json_stats {
                if let Ok(json) = serde_json::to_string_pretty(&snap) {
                    println!("{json}");
                }
            }
            eprintln!(
                "piulink-linux-player: timed out after {}s during connection startup (stage: {})",
                cfg.timeout_secs, snap.last_stage
            );
            if stuck_in_io {
                // Underlying socket connect/read is still blocked in kernel syscall on an
                // unresponsive or non-RTSP endpoint; exit process promptly to honor --timeout-secs.
                std::process::exit(10);
            }
            return ExitCode::from(10);
        }
    };
    if start_rc != 0 {
        let snap = bridge.snapshot(0);
        if cfg.json_stats {
            if let Ok(json) = serde_json::to_string_pretty(&snap) {
                println!("{json}");
            }
        }
        eprintln!(
            "piulink-linux-player: start_connection failed with code {start_rc} (stage: {})",
            snap.last_stage
        );
        return if is_retryable_error(start_rc) {
            ExitCode::from(10)
        } else {
            ExitCode::FAILURE
        };
    }

    let mut hud_mode = if cfg.show_performance_overlay {
        piulink_client_app::HudMode::Simple
    } else {
        piulink_client_app::HudMode::Off
    };
    let mut last_hud_log = Instant::now() - Duration::from_secs(2);
    let linux_hud_log_path: Option<std::path::PathBuf> = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| std::path::PathBuf::from(h).join(".local/share/piulink/logs/stream-hud.jsonl"))
        .or_else(|| {
            std::env::var_os("XDG_RUNTIME_DIR")
                .filter(|d| !d.is_empty())
                .map(|d| std::path::PathBuf::from(d).join("piulink/stream-hud.jsonl"))
        });
    let mut view_only = false;
    let mut viewport_zoom = ViewportZoom::default();
    let mut scaled_buf: Vec<u8> = Vec::new();
    let mut last_frame: Option<DecodedFrame> = None;
    let mut redraw_requested = false;
    let mut last_fps_tick = Instant::now();
    let mut last_fps_frames = 0u64;
    let mut measured_fps = 0.0f64;
    let mut first_frame_sent = false;
    let mut last_ipc_tick = Instant::now();
    let mut exit_code = ExitCode::SUCCESS;
    let mut guide_until: Option<Instant> = Some(Instant::now() + Duration::from_secs(6));
    let mut active_toast: Option<(String, Instant)> = None;
    let mut pointer_bar = LocalPointerBarState::default();
    let mut remote_displays: Vec<DisplayTabInfo> = Vec::new();
    let mut pending_display: Option<PendingDisplaySwitch> = None;
    let mut held_keys: std::collections::HashSet<i16> = std::collections::HashSet::new();
    let mut key_mapping = cfg
        .key_map
        .as_deref()
        .map(KeyMappingTable::from_spec)
        .unwrap_or_default();
    let mut last_cursor_shape = 0i32;
    let pacing_mode = parse_frame_pacing_mode(&cfg.frame_pacing);
    let target_frame_interval = Duration::from_secs_f64(1.0 / f64::from(cfg.fps.max(1)));
    let mut last_present = Instant::now() - target_frame_interval;
    if cfg.desktop_mouse_mode && session::send_piulink_control(4, 1) < 0 {
        eprintln!("piulink-linux-player: initial send_piulink_control(desktopMouseMode) failed");
        if let Some(ref mut ipc_bridge) = ipc {
            let _ = ipc_bridge.send_control_error("desktopMouseMode", "host control send failed");
        }
    }
    if cfg.smart_super_screen {
        // Record smart super-screen preference so the session state reflects the client setting
        // (host display selection is negotiated before launch via Companion /v1/displays/select).
        eprintln!(
            "piulink-linux-player: session prefs pacing={:?} smart_super_screen={} privacy_screen={} lock_on_disconnect={} capture_system_keys={}",
            pacing_mode,
            cfg.smart_super_screen,
            cfg.privacy_screen,
            cfg.lock_on_disconnect,
            cfg.capture_system_keys
        );
    }
    if cfg.privacy_screen && session::send_piulink_control(6, 1) < 0 {
        eprintln!("piulink-linux-player: initial send_piulink_control(privacyScreen) failed");
        if let Some(ref mut ipc_bridge) = ipc {
            let _ = ipc_bridge.send_control_error("setPrivacyScreen", "host control send failed");
        }
    }
    if cfg.lock_on_disconnect && session::send_piulink_control(7, 1) < 0 {
        eprintln!("piulink-linux-player: initial send_piulink_control(lockOnDisconnect) failed");
        if let Some(ref mut ipc_bridge) = ipc {
            let _ = ipc_bridge.send_control_error("setLockOnDisconnect", "host control send failed");
        }
    }

    loop {
        if SIGNAL_STOP_REQUESTED.load(Ordering::Acquire) {
            break;
        }

        // Check remote/engine termination
        if let Some(code) = bridge.terminated_code() {
            if code != 0 {
                eprintln!("piulink-linux-player: session terminated with code {code}");
                exit_code = if is_retryable_termination(code) {
                    ExitCode::from(10)
                } else {
                    ExitCode::FAILURE
                };
            }
            break;
        }

        // Poll IPC control commands
        if let Some(ref mut ipc_bridge) = ipc {
            let mut stop_requested = false;
            for cmd in ipc_bridge.poll_commands() {
                match cmd {
                    IpcCommand::SetBitrateKbps(kbps) => {
                        let rc = session::send_piulink_control(1, kbps);
                        if rc < 0 {
                            eprintln!(
                                "piulink-linux-player: send_piulink_control(bitrate={kbps}) failed (rc={rc})"
                            );
                            let _ = ipc_bridge.send_control_error(
                                "setBitrateKbps",
                                &format!("send_piulink_control failed (rc={rc})"),
                            );
                            active_toast = Some((
                                format!("BITRATE CHANGE FAILED ({kbps} KBPS)"),
                                Instant::now() + Duration::from_millis(2200),
                            ));
                        }
                    }
                    IpcCommand::SetDisplay(idx) => {
                        if ipc_bridge.send_display_select(idx) {
                            pending_display = Some(PendingDisplaySwitch::new(idx, Instant::now()));
                            active_toast = Some((
                                format!("SWITCHING DISPLAY #{}...", idx + 1),
                                Instant::now() + Duration::from_millis(2200),
                            ));
                            redraw_requested = true;
                        } else {
                            eprintln!(
                                "piulink-linux-player: failed to forward SetDisplay({idx}) to client Companion bridge"
                            );
                            let _ = ipc_bridge.send_control_error(
                                "setDisplay",
                                "IPC channel closed or failed writing display selection",
                            );
                        }
                    }
                    IpcCommand::SetDisplays {
                        displays: mut list,
                        applied_display_index,
                    } => {
                        list.sort_by_key(|d| d.index);
                        // Only clear pending_display when this snapshot explicitly confirms the
                        // pending switch target; normal startup/periodic inventory refreshes must
                        // not prematurely clear an in-flight display switch.
                        if let (Some(ref pending), Some(applied_idx)) =
                            (&pending_display, applied_display_index)
                        {
                            if pending.target_index == applied_idx {
                                let target_idx = pending.target_index;
                                pending_display = None;
                                if list.iter().any(|d| d.index == target_idx && d.current) {
                                    active_toast = Some((
                                        format!("DISPLAY #{} HOT-APPLIED", target_idx + 1),
                                        Instant::now() + Duration::from_millis(1800),
                                    ));
                                    session::request_idr();
                                }
                            }
                        }
                        remote_displays = list;
                        pointer_bar.clear_local_presses();
                        if let Some(ref mut win) = window {
                            win.set_top_bar_height(docked_top_bar_height(
                                win.is_fullscreen(),
                                remote_displays.len(),
                            ));
                            let show_guide =
                                guide_until.is_some_and(|until| Instant::now() < until);
                            let ctx = build_bar_hit_ctx(
                                win,
                                show_guide,
                                &remote_displays,
                                pending_display.as_ref().map(|p| p.target_index),
                                view_only,
                            );
                            pointer_bar.refresh_hover_from_last_pos(&ctx);
                        }
                        redraw_requested = true;
                    }
                    IpcCommand::ControlFailed {
                        command,
                        detail,
                        display_index,
                        request_id,
                    } => {
                        if command == "selectDisplay" || command == "setDisplay" {
                            if pending_display.as_ref().is_some_and(|pending| {
                                pending.matches_error(display_index, request_id.as_deref())
                            }) {
                                pending_display = None;
                                active_toast = Some((
                                    format!("DISPLAY SWITCH FAILED: {}", detail.to_ascii_uppercase()),
                                    Instant::now() + Duration::from_millis(2600),
                                ));
                                redraw_requested = true;
                            }
                        }
                    }
                    IpcCommand::SetPrivacyScreen { enabled } => {
                        let rc = session::send_piulink_control(6, if enabled { 1 } else { 0 });
                        if rc < 0 {
                            eprintln!(
                                "piulink-linux-player: send_piulink_control(privacy={enabled}) failed (rc={rc})"
                            );
                            let _ = ipc_bridge.send_control_error(
                                "setPrivacyScreen",
                                &format!("send_piulink_control failed (rc={rc})"),
                            );
                            active_toast = Some((
                                "PRIVACY SCREEN UPDATE FAILED".to_string(),
                                Instant::now() + Duration::from_millis(2200),
                            ));
                        }
                    }
                    IpcCommand::SetLockOnDisconnect { enabled } => {
                        let rc = session::send_piulink_control(7, if enabled { 1 } else { 0 });
                        if rc < 0 {
                            eprintln!(
                                "piulink-linux-player: send_piulink_control(lockOnDisconnect={enabled}) failed (rc={rc})"
                            );
                            let _ = ipc_bridge.send_control_error(
                                "setLockOnDisconnect",
                                &format!("send_piulink_control failed (rc={rc})"),
                            );
                            active_toast = Some((
                                "LOCK-ON-DISCONNECT UPDATE FAILED".to_string(),
                                Instant::now() + Duration::from_millis(2200),
                            ));
                        }
                    }
                    IpcCommand::SendKeyChord { vk, modifiers } => {
                        if !view_only {
                            send_key_chord(vk, modifiers);
                        }
                    }
                    IpcCommand::SendCtrlAltDel => {
                        if !view_only {
                            send_key_chord(0x2E, MODIFIER_CTRL | MODIFIER_ALT);
                        }
                    }
                    IpcCommand::ToggleMute => {
                        let _ = bridge.toggle_mute();
                    }
                    IpcCommand::ToggleViewOnly => {
                        view_only = !view_only;
                        pointer_bar.clear_local_presses();
                        if let Some(ref mut win) = window {
                            win.set_view_only(view_only);
                        }
                        if view_only {
                            for vk in held_keys.drain() {
                                session::send_keyboard_input(vk, KEY_ACTION_UP, 0, 0);
                            }
                            key_mapping.clear_held();
                            for btn in pointer_bar.drain_held_buttons() {
                                session::send_mouse_button(BUTTON_ACTION_RELEASE, btn);
                            }
                        }
                        if let Some(ref win) = window {
                            let show_guide =
                                guide_until.is_some_and(|until| Instant::now() < until);
                            let ctx = build_bar_hit_ctx(
                                win,
                                show_guide,
                                &remote_displays,
                                pending_display.as_ref().map(|p| p.target_index),
                                view_only,
                            );
                            pointer_bar.refresh_hover_from_last_pos(&ctx);
                        }
                        active_toast = Some((
                            if view_only {
                                "VIEW-ONLY: ON (INPUT PAUSED)".to_string()
                            } else {
                                "VIEW-ONLY: OFF".to_string()
                            },
                            Instant::now() + Duration::from_millis(2200),
                        ));
                    }
                    IpcCommand::ToggleStats => {
                        hud_mode = hud_mode.next();
                        let label = match hud_mode {
                            piulink_client_app::HudMode::Off => "HUD: OFF",
                            piulink_client_app::HudMode::Simple => "HUD: SIMPLE",
                            piulink_client_app::HudMode::Detailed => "HUD: DETAIL (LOGGING ON)",
                        };
                        active_toast = Some((
                            label.to_string(),
                            Instant::now() + Duration::from_millis(2200),
                        ));
                    }
                    IpcCommand::ToggleFullscreen => {
                        pointer_bar.clear_local_presses();
                        if let Some(ref mut win) = window {
                            win.toggle_fullscreen();
                            win.set_top_bar_height(docked_top_bar_height(
                                win.is_fullscreen(),
                                remote_displays.len(),
                            ));
                            guide_until = if win.is_fullscreen() {
                                Some(Instant::now() + Duration::from_secs(6))
                            } else {
                                None
                            };
                            let ctx = build_bar_hit_ctx(
                                win,
                                guide_until.is_some(),
                                &remote_displays,
                                pending_display.as_ref().map(|p| p.target_index),
                                view_only,
                            );
                            pointer_bar.refresh_hover_from_last_pos(&ctx);
                            redraw_requested = true;
                        }
                    }
                    IpcCommand::SetViewportZoom(percent) => {
                        viewport_zoom = ViewportZoom::from_percent(percent);
                        if let Some(ref mut win) = window {
                            win.set_viewport_zoom(viewport_zoom);
                        }
                        active_toast = Some((
                            format_zoom_toast(viewport_zoom),
                            Instant::now() + Duration::from_millis(2200),
                        ));
                        redraw_requested = true;
                    }
                    IpcCommand::ZoomIn => {
                        viewport_zoom = viewport_zoom.zoom_in();
                        if let Some(ref mut win) = window {
                            win.set_viewport_zoom(viewport_zoom);
                        }
                        active_toast = Some((
                            format_zoom_toast(viewport_zoom),
                            Instant::now() + Duration::from_millis(2200),
                        ));
                        redraw_requested = true;
                    }
                    IpcCommand::ZoomOut => {
                        viewport_zoom = viewport_zoom.zoom_out();
                        if let Some(ref mut win) = window {
                            win.set_viewport_zoom(viewport_zoom);
                        }
                        active_toast = Some((
                            format_zoom_toast(viewport_zoom),
                            Instant::now() + Duration::from_millis(2200),
                        ));
                        redraw_requested = true;
                    }
                    IpcCommand::ZoomReset => {
                        viewport_zoom.reset();
                        if let Some(ref mut win) = window {
                            win.set_viewport_zoom(viewport_zoom);
                        }
                        active_toast = Some((
                            format_zoom_toast(viewport_zoom),
                            Instant::now() + Duration::from_millis(2200),
                        ));
                        redraw_requested = true;
                    }
                    IpcCommand::CycleViewportZoom => {
                        viewport_zoom = viewport_zoom.cycle();
                        if let Some(ref mut win) = window {
                            win.set_viewport_zoom(viewport_zoom);
                        }
                        active_toast = Some((
                            format_zoom_toast(viewport_zoom),
                            Instant::now() + Duration::from_millis(2200),
                        ));
                        redraw_requested = true;
                    }
                    IpcCommand::Stop => stop_requested = true,
                }
            }
            if stop_requested {
                break;
            }
        }

        // Headless frame target & timeout check
        if cfg.headless {
            if let Some(target) = cfg.headless_frames {
                if bridge.frames_decoded() >= target {
                    break;
                }
            }
            if started.elapsed() >= timeout {
                if let Some(target) = cfg.headless_frames {
                    if bridge.frames_decoded() < target {
                        eprintln!(
                            "piulink-linux-player: timed out after {}s waiting for {} frames (got {})",
                            cfg.timeout_secs,
                            target,
                            bridge.frames_decoded()
                        );
                        exit_code = ExitCode::from(10);
                    }
                }
                break;
            }
        }

        // Handle X11 window events
        if let Some(ref mut win) = window {
            let mut quit = false;
            let now_ev = Instant::now();
            if guide_until.is_some_and(|until| now_ev >= until) {
                guide_until = None;
                let ctx = build_bar_hit_ctx(
                    win,
                    false,
                    &remote_displays,
                    pending_display.as_ref().map(|p| p.target_index),
                    view_only,
                );
                pointer_bar.refresh_hover_from_last_pos(&ctx);
                redraw_requested = true;
            }
            for ev in win.poll_events() {
                let show_guide = guide_until.is_some();
                let cur_pending = pending_display.as_ref().map(|p| p.target_index);
                match ev {
                    WindowEvent::CloseRequested => quit = true,
                    WindowEvent::FocusOut => {
                        for vk in held_keys.drain() {
                            session::send_keyboard_input(vk, KEY_ACTION_UP, 0, 0);
                        }
                        key_mapping.clear_held();
                        for btn in pointer_bar.on_focus_out() {
                            session::send_mouse_button(BUTTON_ACTION_RELEASE, btn);
                        }
                    }
                    WindowEvent::Resized { .. } => {
                        pointer_bar.clear_local_presses();
                        let ctx = build_bar_hit_ctx(
                            win,
                            show_guide,
                            &remote_displays,
                            cur_pending,
                            view_only,
                        );
                        pointer_bar.refresh_hover_from_last_pos(&ctx);
                        redraw_requested = true;
                    }
                    WindowEvent::Hotkey(hk) => match hk {
                        PlayerHotkey::Quit => quit = true,
                        PlayerHotkey::ToggleStats => {
                            hud_mode = hud_mode.next();
                            let label = match hud_mode {
                                piulink_client_app::HudMode::Off => "HUD: OFF",
                                piulink_client_app::HudMode::Simple => "HUD: SIMPLE",
                                piulink_client_app::HudMode::Detailed => "HUD: DETAIL (LOGGING ON)",
                            };
                            active_toast = Some((
                                label.to_string(),
                                Instant::now() + Duration::from_millis(2200),
                            ));
                            redraw_requested = true;
                        }
                        PlayerHotkey::ToggleFullscreen => {
                            pointer_bar.clear_local_presses();
                            win.toggle_fullscreen();
                            win.set_top_bar_height(docked_top_bar_height(
                                win.is_fullscreen(),
                                remote_displays.len(),
                            ));
                            guide_until = if win.is_fullscreen() {
                                Some(Instant::now() + Duration::from_secs(6))
                            } else {
                                None
                            };
                            let ctx = build_bar_hit_ctx(
                                win,
                                guide_until.is_some(),
                                &remote_displays,
                                cur_pending,
                                view_only,
                            );
                            pointer_bar.refresh_hover_from_last_pos(&ctx);
                            redraw_requested = true;
                        }
                        PlayerHotkey::SelectDisplay(slot) => {
                            let idx_zero = (slot as usize).saturating_sub(1);
                            let target_idx = remote_displays
                                .get(idx_zero)
                                .map(|d| d.index)
                                .unwrap_or(idx_zero as i32);
                            let already_current = pending_display.is_none()
                                && remote_displays
                                    .iter()
                                    .any(|d| d.index == target_idx && d.current);
                            if !already_current {
                                if let Some(ref mut ipc_bridge) = ipc {
                                    if ipc_bridge.send_display_select(target_idx) {
                                        pending_display = Some(PendingDisplaySwitch::new(
                                            target_idx,
                                            Instant::now(),
                                        ));
                                        active_toast = Some((
                                            format!("SWITCHING TO SCREEN #{slot}..."),
                                            Instant::now() + Duration::from_millis(2200),
                                        ));
                                        redraw_requested = true;
                                    }
                                }
                            }
                        }
                        PlayerHotkey::ToggleMouseCapture => {
                            pointer_bar.clear_local_presses();
                            win.toggle_mouse_capture();
                            let ctx = build_bar_hit_ctx(
                                win,
                                show_guide,
                                &remote_displays,
                                cur_pending,
                                view_only,
                            );
                            pointer_bar.refresh_hover_from_last_pos(&ctx);
                            let label = if win.is_pointer_grabbed() {
                                "MOUSE LOCKED | CTRL+ALT+SHIFT+Z TO RELEASE"
                            } else {
                                "DESKTOP MOUSE MODE"
                            };
                            active_toast = Some((
                                label.to_string(),
                                Instant::now() + Duration::from_millis(2600),
                            ));
                            redraw_requested = true;
                        }
                        PlayerHotkey::ZoomIn => {
                            viewport_zoom = viewport_zoom.zoom_in();
                            win.set_viewport_zoom(viewport_zoom);
                            active_toast = Some((
                                format_zoom_toast(viewport_zoom),
                                Instant::now() + Duration::from_millis(2200),
                            ));
                            redraw_requested = true;
                        }
                        PlayerHotkey::ZoomOut => {
                            viewport_zoom = viewport_zoom.zoom_out();
                            win.set_viewport_zoom(viewport_zoom);
                            active_toast = Some((
                                format_zoom_toast(viewport_zoom),
                                Instant::now() + Duration::from_millis(2200),
                            ));
                            redraw_requested = true;
                        }
                        PlayerHotkey::ZoomReset => {
                            viewport_zoom.reset();
                            win.set_viewport_zoom(viewport_zoom);
                            active_toast = Some((
                                format_zoom_toast(viewport_zoom),
                                Instant::now() + Duration::from_millis(2200),
                            ));
                            redraw_requested = true;
                        }
                    },
                    WindowEvent::Key {
                        vk_moonlight,
                        action,
                        modifiers,
                    } => {
                        if let Some(ev) = remap_key_event(
                            &mut key_mapping,
                            vk_moonlight,
                            action,
                            modifiers,
                            &mut held_keys,
                            view_only,
                        ) {
                            session::send_keyboard_input(
                                ev.vk_moonlight,
                                ev.action,
                                ev.modifiers,
                                ev.flags,
                            );
                        }
                    }
                    WindowEvent::MouseButton { button, action, x, y } => {
                        let ctx = build_bar_hit_ctx(
                            win,
                            show_guide,
                            &remote_displays,
                            cur_pending,
                            view_only,
                        );
                        match pointer_bar.handle_mouse_button(&ctx, button, action, x, y) {
                            MouseButtonOutcome::Local(Some(act)) => match act {
                                FloatingBarAction::SelectDisplay(target_idx) => {
                                    let already_current = pending_display.is_none()
                                        && remote_displays
                                            .iter()
                                            .any(|d| d.index == target_idx && d.current);
                                    if !already_current {
                                        if let Some(ref mut ipc_bridge) = ipc {
                                            if ipc_bridge.send_display_select(target_idx) {
                                                pending_display = Some(PendingDisplaySwitch::new(
                                                    target_idx,
                                                    Instant::now(),
                                                ));
                                                let slot_no = remote_displays
                                                    .iter()
                                                    .position(|d| d.index == target_idx)
                                                    .map(|p| p + 1)
                                                    .unwrap_or((target_idx + 1) as usize);
                                                active_toast = Some((
                                                    format!("SWITCHING TO SCREEN #{slot_no}..."),
                                                    Instant::now() + Duration::from_millis(2200),
                                                ));
                                                redraw_requested = true;
                                            }
                                        }
                                    }
                                }
                                FloatingBarAction::ToggleFullscreen => {
                                    win.toggle_fullscreen();
                                    win.set_top_bar_height(docked_top_bar_height(
                                        win.is_fullscreen(),
                                        remote_displays.len(),
                                    ));
                                    guide_until = if win.is_fullscreen() {
                                        Some(Instant::now() + Duration::from_secs(6))
                                    } else {
                                        None
                                    };
                                    let updated_ctx = build_bar_hit_ctx(
                                        win,
                                        guide_until.is_some(),
                                        &remote_displays,
                                        pending_display.as_ref().map(|p| p.target_index),
                                        view_only,
                                    );
                                    pointer_bar.refresh_hover_from_last_pos(&updated_ctx);
                                    redraw_requested = true;
                                }
                                FloatingBarAction::CycleZoom => {
                                    viewport_zoom = viewport_zoom.cycle();
                                    win.set_viewport_zoom(viewport_zoom);
                                    active_toast = Some((
                                        format_zoom_toast(viewport_zoom),
                                        Instant::now() + Duration::from_millis(2200),
                                    ));
                                    redraw_requested = true;
                                }
                                FloatingBarAction::ToggleHud => {
                                    hud_mode = hud_mode.next();
                                    let label = match hud_mode {
                                        piulink_client_app::HudMode::Off => "HUD: OFF",
                                        piulink_client_app::HudMode::Simple => "HUD: SIMPLE",
                                        piulink_client_app::HudMode::Detailed => {
                                            "HUD: DETAIL (LOGGING ON)"
                                        }
                                    };
                                    active_toast = Some((
                                        label.to_string(),
                                        Instant::now() + Duration::from_millis(2200),
                                    ));
                                    redraw_requested = true;
                                }
                                FloatingBarAction::Disconnect => {
                                    quit = true;
                                }
                                FloatingBarAction::DismissGuide => {
                                    guide_until = None;
                                    let updated_ctx = build_bar_hit_ctx(
                                        win,
                                        false,
                                        &remote_displays,
                                        pending_display.as_ref().map(|p| p.target_index),
                                        view_only,
                                    );
                                    pointer_bar.refresh_hover_from_last_pos(&updated_ctx);
                                    redraw_requested = true;
                                }
                            },
                            MouseButtonOutcome::Local(None) | MouseButtonOutcome::Ignored => {}
                            MouseButtonOutcome::Remote {
                                button,
                                action,
                                send_position,
                            } => {
                                if action == BUTTON_ACTION_PRESS {
                                    win.maybe_recapture_pointer_on_canvas_click();
                                }
                                if send_position {
                                    let (mx, my, ref_w, ref_h) =
                                        normalize_pointer_to_zoomed_viewport(
                                            x,
                                            y,
                                            win.zoomed_video_viewport(),
                                        );
                                    session::send_mouse_position(mx, my, ref_w, ref_h);
                                }
                                session::send_mouse_button(action, button);
                            }
                        }
                    }
                    WindowEvent::MouseAbsolute {
                        x,
                        y,
                        ref_w,
                        ref_h,
                        win_x,
                        win_y,
                    } => {
                        let ctx = build_bar_hit_ctx(
                            win,
                            show_guide,
                            &remote_displays,
                            cur_pending,
                            view_only,
                        );
                        let over_bar = pointer_bar.refresh_hover_at(&ctx, win_x, win_y);
                        if !view_only && !over_bar {
                            session::send_mouse_position(x, y, ref_w, ref_h);
                        }
                    }
                    WindowEvent::MouseRelative { dx, dy } => {
                        if !view_only {
                            session::send_mouse_move(dx, dy);
                        }
                    }
                    WindowEvent::ScrollVertical { delta, x, y } => {
                        let ctx = build_bar_hit_ctx(
                            win,
                            show_guide,
                            &remote_displays,
                            cur_pending,
                            view_only,
                        );
                        if pointer_bar.handle_wheel(&ctx, x, y) {
                            session::send_high_res_scroll(delta);
                        }
                    }
                    WindowEvent::ScrollHorizontal { delta, x, y } => {
                        let ctx = build_bar_hit_ctx(
                            win,
                            show_guide,
                            &remote_displays,
                            cur_pending,
                            view_only,
                        );
                        if pointer_bar.handle_wheel(&ctx, x, y) {
                            session::send_high_res_hscroll(delta);
                        }
                    }
                    WindowEvent::FilesDropped {
                        paths,
                        drop_nx,
                        drop_ny,
                    } => {
                        if !view_only && !paths.is_empty() {
                            let sent_over_ipc = ipc.as_mut().is_some_and(|ipc_bridge| {
                                ipc_bridge.send_dropped_files(&paths, drop_nx, drop_ny)
                            });
                            if !sent_over_ipc {
                                let event = serde_json::json!({
                                    "protocolVersion": 1,
                                    "sendDroppedFiles": {
                                        "paths": paths,
                                        "dropNx": drop_nx,
                                        "dropNy": drop_ny,
                                    }
                                });
                                println!("{event}");
                            }
                            active_toast = Some((
                                format!("COPYING {} FILE(S) TO HOST...", paths.len()),
                                Instant::now() + Duration::from_millis(2400),
                            ));
                        }
                    }
                }
            }
            if quit {
                break;
            }
            let shape = session::get_piulink_ack(5);
            if shape >= 0 && shape != last_cursor_shape {
                last_cursor_shape = shape;
                win.set_remote_cursor_shape(shape, view_only);
            }
        }

        // Enforce the 10s display-switch timeout regardless of whether new video frames arrive.
        if pending_display
            .as_ref()
            .is_some_and(|pending| pending.is_timed_out(Instant::now()))
        {
            pending_display = None;
            active_toast = Some((
                "DISPLAY SWITCH TIMED OUT".to_string(),
                Instant::now() + Duration::from_millis(2400),
            ));
            redraw_requested = true;
        }

        // Present latest decoded video frame according to frame_pacing policy, or re-present
        // the cached last frame immediately when viewport_zoom / overlay state changes.
        let mut presented = false;
        if let (Some(ref mut win), Some(ref queue)) = (&mut window, &frame_queue) {
            let mut latest: Option<DecodedFrame> = None;
            if let Ok(mut q) = queue.lock() {
                match pacing_mode {
                    FramePacingMode::LowestLatency | FramePacingMode::Balanced => {
                        latest = q.pop_back();
                        q.clear();
                    }
                    FramePacingMode::SmoothestVideo => {
                        let elapsed = last_present.elapsed();
                        if elapsed >= target_frame_interval {
                            if elapsed >= target_frame_interval.mul_f32(1.5) {
                                latest = q.pop_back();
                                q.clear();
                            } else {
                                latest = q.pop_front();
                            }
                        }
                    }
                }
            }
            let has_new_frame = latest.is_some();
            if let Some(frame) = latest {
                last_frame = Some(frame);
                redraw_requested = true;
            }
            if redraw_requested {
                redraw_requested = false;
                if let Some(ref frame) = last_frame {
                    presented = true;
                    if has_new_frame {
                        last_present = Instant::now();
                    }
                    win.set_video_size(frame.width, frame.height);
                    let top_bar_h = win.effective_top_bar_height();
                    let cur_pending = pending_display.as_ref().map(|p| p.target_index);
                    let (win_w, win_h) = win.size();
                    if top_bar_h == 0
                        && !viewport_zoom.is_zoomed()
                        && frame.width == win_w
                        && frame.height == win_h
                    {
                        scaled_buf.resize(frame.bgrx.len(), 0);
                        scaled_buf.copy_from_slice(&frame.bgrx);
                    } else {
                        scale_bgrx_bilinear_with_top_bar_and_zoom(
                            &frame.bgrx,
                            frame.width,
                            frame.height,
                            win_w,
                            win_h,
                            top_bar_h,
                            viewport_zoom.percent(),
                            &mut scaled_buf,
                        );
                    }
                    let show_guide = guide_until.is_some_and(|until| Instant::now() < until);
                    let show_bar = pointer_bar.show_bar(win.is_pointer_grabbed(), show_guide);
                    if hud_mode.is_visible() {
                        let rtt = current_rtt_ms();
                        let zoom_suffix = if viewport_zoom.is_zoomed() {
                            format!(" ZOOM:{}", viewport_zoom.label())
                        } else {
                            String::new()
                        };
                        let hud = if hud_mode.should_log_detailed() {
                            if last_hud_log.elapsed() >= Duration::from_secs(1) {
                                last_hud_log = Instant::now();
                                let snap = piulink_client_app::HudSnapshot {
                                    width: frame.width as u32,
                                    height: frame.height as u32,
                                    codec: cfg.codec.clone(),
                                    decoder_backend: "Linux Native".to_string(),
                                    audio_backend: "PulseAudio/ALSA".to_string(),
                                    received_fps: measured_fps as f32,
                                    decoded_fps: measured_fps as f32,
                                    rendered_fps: measured_fps as f32,
                                    bitrate_mbps: cfg.bitrate_kbps as f32 / 1000.0,
                                    target_bitrate_mbps: cfg.bitrate_kbps as f32 / 1000.0,
                                    rtt_ms: rtt.max(0) as u32,
                                    ..Default::default()
                                };
                                let line = snap.format_detailed_log_jsonl("linux");
                                if let Some(ref log_path) = linux_hud_log_path {
                                    let _ = piulink_client_app::append_bounded_log_line(
                                        log_path,
                                        &line,
                                        piulink_client_app::DEFAULT_GLOBAL_LOG_MAX_BYTES,
                                    );
                                }
                            }
                            format!(
                                "DETAIL FPS:{:.1} RTT:{}MS {}X{} {}KBPS{} LOG:ON",
                                measured_fps, rtt, frame.width, frame.height, cfg.bitrate_kbps, zoom_suffix
                            )
                        } else {
                            format!(
                                "FPS:{:.0} RTT:{}MS {}X{}{}",
                                measured_fps, rtt, frame.width, frame.height, zoom_suffix
                            )
                        };
                        let hud_top_offset = stats_banner_top_offset(
                            win_w,
                            win_h,
                            win.is_fullscreen(),
                            show_bar,
                            show_guide,
                            &remote_displays,
                            cur_pending,
                        )
                        .max(top_bar_h);
                        draw_stats_banner_with_top_offset(
                            &mut scaled_buf,
                            win_w,
                            win_h,
                            &hud,
                            hud_top_offset,
                        );
                    }
                    draw_multi_display_bar_overlay(
                        &mut scaled_buf,
                        win_w,
                        win_h,
                        win.is_fullscreen(),
                        show_bar,
                        show_guide,
                        pointer_bar.hovered_action,
                        &remote_displays,
                        cur_pending,
                        viewport_zoom.percent(),
                    );
                    if let Some((ref msg, until)) = active_toast {
                        if Instant::now() < until {
                            draw_toast_pill(&mut scaled_buf, win_w, win_h, msg);
                        } else {
                            active_toast = None;
                        }
                    }
                    win.present_bgrx(&scaled_buf, win_w, win_h);
                }
            }
        }

        // Update FPS & IPC telemetry
        let now = Instant::now();
        let fps_elapsed = now.duration_since(last_fps_tick);
        if fps_elapsed >= Duration::from_secs(1) {
            let total = bridge.frames_decoded();
            let delta = total.saturating_sub(last_fps_frames);
            measured_fps = delta as f64 / fps_elapsed.as_secs_f64();
            last_fps_frames = total;
            last_fps_tick = now;
        }

        if let Some(ref mut ipc_bridge) = ipc {
            let decoded = bridge.frames_decoded();
            let send_first = !first_frame_sent && decoded > 0;
            if send_first || now.duration_since(last_ipc_tick) >= Duration::from_millis(500) {
                if send_first {
                    first_frame_sent = true;
                }
                last_ipc_tick = now;
                ipc_bridge.send_telemetry(&TelemetryMessage {
                    protocol_version: 1,
                    phase: if decoded > 0 {
                        "streaming".to_string()
                    } else {
                        "waitingForFirstFrame".to_string()
                    },
                    first_frame: send_first,
                    fps: measured_fps,
                    decoded_frames: decoded,
                    audio_packets: bridge.audio_packets_played(),
                    rtt_ms: current_rtt_ms(),
                });
            }
        }

        if !presented {
            let sleep_us = idle_sleep_us(pacing_mode, cfg.fps);
            thread::sleep(Duration::from_micros(sleep_us));
        }
    }

    key_mapping.clear_held();
    let final_rtt_ms = current_rtt_ms();
    session::stop_connection();
    // Capture a single final snapshot after stop_connection() so exit-code evaluation
    // and JSON stats always observe the exact same frame count (B465-02).
    let snap = bridge.snapshot(final_rtt_ms);

    if exit_code == ExitCode::SUCCESS {
        if let Some(target) = cfg.headless_frames {
            if snap.frames_decoded < target {
                eprintln!(
                    "piulink-linux-player: exited early before reaching headless frame target {target} (got {})",
                    snap.frames_decoded
                );
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    if cfg.json_stats {
        if let Ok(json) = serde_json::to_string_pretty(&snap) {
            println!("{json}");
        }
    }
    exit_code
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_cli_args(&args) {
        Ok(CliAction::Help) => {
            print_help();
            ExitCode::SUCCESS
        }
        Ok(CliAction::Version) => {
            println!("{VERSION}");
            ExitCode::SUCCESS
        }
        Ok(CliAction::ProbeCodecs) => {
            let summary = ProbeSummary {
                version: VERSION,
                ffmpeg: probe_ffmpeg(),
                audio: probe_pulse_audio(),
                x11: probe_x11(),
            };
            match serde_json::to_string_pretty(&summary) {
                Ok(json) => {
                    println!("{json}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("piulink-linux-player: failed to serialize probe: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Ok(CliAction::Run(cfg)) => run_session(*cfg),
        Err(err) => {
            eprintln!("piulink-linux-player: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_pacing_modes_and_idle_sleep() {
        assert_eq!(parse_frame_pacing_mode("lowest_latency"), FramePacingMode::LowestLatency);
        assert_eq!(parse_frame_pacing_mode("smoothest_video"), FramePacingMode::SmoothestVideo);
        assert_eq!(parse_frame_pacing_mode("balanced"), FramePacingMode::Balanced);
        assert_eq!(parse_frame_pacing_mode("unknown"), FramePacingMode::Balanced);
        assert!(
            idle_sleep_us(FramePacingMode::LowestLatency, 60)
                < idle_sleep_us(FramePacingMode::SmoothestVideo, 60)
        );
    }

    #[test]
    fn resolve_packet_size_uses_1024_for_loopback_overlay_and_remote() {
        let mut cfg = PlayerConfig::default();
        cfg.peer_address = Some("127.0.0.1".into());
        assert_eq!(resolve_packet_size(&cfg), 1024);

        cfg.peer_address = Some("127.42.10.9".into());
        cfg.packet_size = Some(1392);
        assert_eq!(resolve_packet_size(&cfg), 1024);

        cfg.peer_address = Some("::1".into());
        cfg.packet_size = None;
        assert_eq!(resolve_packet_size(&cfg), 1024);

        cfg.peer_address = Some("100.64.12.3".into());
        assert_eq!(resolve_packet_size(&cfg), 1024);

        cfg.peer_address = Some("192.168.1.50".into());
        cfg.streaming_remotely = 0;
        assert_eq!(resolve_packet_size(&cfg), 1392);

        cfg.streaming_remotely = 1;
        assert_eq!(resolve_packet_size(&cfg), 1024);
    }

    #[test]
    fn pending_display_error_filtering_ignores_stale_and_unbound_errors() {
        let now = Instant::now();
        let pending = PendingDisplaySwitch::new(2, now);

        // Stale error for display 1 must NOT clear newer pending switch for display 2.
        assert!(!pending.matches_error(Some(1), None));
        // Unbound/uncorrelated error with neither displayIndex nor requestId must NOT clear.
        assert!(!pending.matches_error(None, None));
        // Matching target display clears pending switch.
        assert!(pending.matches_error(Some(2), None));

        // When requestId is bound, stale requestId for the SAME display must NOT clear.
        let pending_req = PendingDisplaySwitch {
            target_index: 2,
            request_id: Some("req-2".to_string()),
            started_at: now,
        };
        assert!(!pending_req.matches_error(Some(2), Some("req-1")));
        assert!(pending_req.matches_error(Some(2), Some("req-2")));
        assert!(pending_req.matches_error(None, Some("req-2")));

        // Timeout fires at >= 10s even without any incoming frames.
        assert!(!pending.is_timed_out(now + Duration::from_secs(9)));
        assert!(pending.is_timed_out(now + Duration::from_secs(10)));
    }

    fn two_displays() -> Vec<DisplayTabInfo> {
        vec![
            DisplayTabInfo {
                index: 0,
                title: "Display 1".to_string(),
                primary: true,
                current: true,
                ..Default::default()
            },
            DisplayTabInfo {
                index: 1,
                title: "Display 2".to_string(),
                primary: false,
                current: false,
                ..Default::default()
            },
        ]
    }

    #[test]
    fn b424_01_focus_out_after_local_bar_press_does_not_swallow_next_canvas_release() {
        let displays = two_displays();
        let top_h = docked_top_bar_height(false, displays.len());
        let ctx = BarHitContext {
            win_w: 1280,
            win_h: 720,
            is_fullscreen: false,
            pointer_grabbed: false,
            show_guide: false,
            effective_top_bar_height: top_h,
            remote_displays: &displays,
            pending_display: None,
            view_only: false,
        };
        let mut state = LocalPointerBarState::default();

        // 1. Left press inside docked local bar is consumed locally.
        assert!(matches!(
            state.handle_mouse_button(&ctx, BUTTON_LEFT, BUTTON_ACTION_PRESS, 120, 16),
            MouseButtonOutcome::Local(_)
        ));
        assert!(state.locally_consumed_buttons.contains(&BUTTON_LEFT));

        // 2. FocusOut occurs before the matching release arrives (release lost).
        assert!(state.on_focus_out().is_empty());
        assert!(state.locally_consumed_buttons.is_empty());

        // 3. Refocus: normal canvas press + release must emit full remote DOWN + UP.
        assert_eq!(
            state.handle_mouse_button(&ctx, BUTTON_LEFT, BUTTON_ACTION_PRESS, 640, 360),
            MouseButtonOutcome::Remote {
                button: BUTTON_LEFT,
                action: BUTTON_ACTION_PRESS,
                send_position: true,
            }
        );
        assert_eq!(
            state.handle_mouse_button(&ctx, BUTTON_LEFT, BUTTON_ACTION_RELEASE, 640, 360),
            MouseButtonOutcome::Remote {
                button: BUTTON_LEFT,
                action: BUTTON_ACTION_RELEASE,
                send_position: false,
            }
        );
    }

    #[test]
    fn b424_02_wheel_uses_live_coordinates_after_resize_and_bar_visibility_change() {
        let mut state = LocalPointerBarState::default();

        // Single-display windowed mode: hover top-center of 800x600 window -> bar_hovered = true.
        let small_ctx = BarHitContext {
            win_w: 800,
            win_h: 600,
            is_fullscreen: false,
            pointer_grabbed: false,
            show_guide: false,
            effective_top_bar_height: 0,
            remote_displays: &[],
            pending_display: None,
            view_only: false,
        };
        assert!(state.refresh_hover_at(&small_ctx, 400, 10));
        assert!(state.bar_hovered);

        // Resize to 1600x900: centered floating bar shifts right; (400, 10) is now on canvas.
        let wide_ctx = BarHitContext {
            win_w: 1600,
            win_h: 900,
            ..small_ctx
        };
        // Even before any MouseAbsolute, wheel at (400, 10) recomputes live hit-testing and forwards.
        assert!(state.handle_wheel(&wide_ctx, 400, 10));
        assert!(!state.bar_hovered);

        // Wheel directly over the live centered bar at (800, 10) is blocked locally.
        assert!(!state.handle_wheel(&wide_ctx, 800, 10));
        assert!(state.bar_hovered);

        // Resizing back / refresh_hover_from_last_pos clears stale bar_hovered when layout moves.
        state.refresh_hover_from_last_pos(&small_ctx);
        assert!(!state.bar_hovered);

        // Bar visibility change: docked multi-display bar -> single display removes top strip.
        let displays = two_displays();
        let multi_ctx = BarHitContext {
            win_w: 1280,
            win_h: 720,
            is_fullscreen: false,
            pointer_grabbed: false,
            show_guide: false,
            effective_top_bar_height: docked_top_bar_height(false, displays.len()),
            remote_displays: &displays,
            pending_display: None,
            view_only: false,
        };
        assert!(state.refresh_hover_at(&multi_ctx, 100, 20));
        assert!(state.bar_hovered);
        assert!(!state.handle_wheel(&multi_ctx, 100, 20));

        // Displays drop to 1 (no docked top strip): wheel at (100, 20) must forward remotely.
        let single_ctx = BarHitContext {
            effective_top_bar_height: 0,
            remote_displays: &[],
            ..multi_ctx
        };
        assert!(state.handle_wheel(&single_ctx, 100, 20));
        assert!(!state.bar_hovered);
    }

    #[test]
    fn b424_03_non_left_docked_strip_click_emits_zero_remote_events_and_canvas_drag_releases() {
        use piulink_linux_player::keymap::{BUTTON_MIDDLE, BUTTON_RIGHT, BUTTON_X1};

        let displays = two_displays();
        let top_h = docked_top_bar_height(false, displays.len());
        let ctx = BarHitContext {
            win_w: 1280,
            win_h: 720,
            is_fullscreen: false,
            pointer_grabbed: false,
            show_guide: false,
            effective_top_bar_height: top_h,
            remote_displays: &displays,
            pending_display: None,
            view_only: false,
        };
        let mut state = LocalPointerBarState::default();

        // Right, middle, and extra button press + release on docked strip emit 0 remote events.
        for btn in [BUTTON_RIGHT, BUTTON_MIDDLE, BUTTON_X1] {
            assert_eq!(
                state.handle_mouse_button(&ctx, btn, BUTTON_ACTION_PRESS, 60, 16),
                MouseButtonOutcome::Local(None)
            );
            assert_eq!(
                state.handle_mouse_button(&ctx, btn, BUTTON_ACTION_RELEASE, 60, 16),
                MouseButtonOutcome::Local(None)
            );
            // Extra unmatched release also never emits a remote UP.
            assert_eq!(
                state.handle_mouse_button(&ctx, btn, BUTTON_ACTION_RELEASE, 400, 400),
                MouseButtonOutcome::Ignored
            );
        }

        // Canvas press -> drag over docked bar -> release still emits full remote DOWN + UP.
        for btn in [BUTTON_LEFT, BUTTON_RIGHT, BUTTON_MIDDLE] {
            assert_eq!(
                state.handle_mouse_button(&ctx, btn, BUTTON_ACTION_PRESS, 640, 360),
                MouseButtonOutcome::Remote {
                    button: btn,
                    action: BUTTON_ACTION_PRESS,
                    send_position: true,
                }
            );
            assert_eq!(
                state.handle_mouse_button(&ctx, btn, BUTTON_ACTION_RELEASE, 60, 16),
                MouseButtonOutcome::Remote {
                    button: btn,
                    action: BUTTON_ACTION_RELEASE,
                    send_position: false,
                }
            );
        }
    }

    #[test]
    fn startup_watchdog_interrupts_on_signal_or_headless_timeout() {
        let stop_called = Arc::new(AtomicBool::new(false));
        let stop_called_ref = Arc::clone(&stop_called);
        let sig_flag = AtomicBool::new(true);
        let outcome = run_start_connection_bounded(
            build_start_params(&PlayerConfig {
                endpoint: "127.0.0.1:1".into(),
                ..PlayerConfig::default()
            }),
            Some(Instant::now() + Duration::from_secs(5)),
            &sig_flag,
            move || {
                stop_called_ref.store(true, Ordering::Release);
            },
        );
        assert!(matches!(outcome, StartupOutcome::SignalInterrupted));
        assert!(stop_called.load(Ordering::Acquire));

        let timeout_stop = Arc::new(AtomicBool::new(false));
        let timeout_stop_ref = Arc::clone(&timeout_stop);
        let no_sig = AtomicBool::new(false);
        let t0 = Instant::now();
        let timed_out = run_start_connection_bounded(
            build_start_params(&PlayerConfig {
                endpoint: "127.0.0.1:1".into(),
                ..PlayerConfig::default()
            }),
            Some(Instant::now()),
            &no_sig,
            move || {
                timeout_stop_ref.store(true, Ordering::Release);
            },
        );
        assert!(matches!(timed_out, StartupOutcome::TimedOut { .. }));
        assert!(timeout_stop.load(Ordering::Acquire));
        assert!(t0.elapsed() < Duration::from_secs(1));
    }
}
