use piulink_client_engine::{
    key_mapping::KeyMappingTable,
    platform::register_platform_bridge,
    session::{self, StartParams},
};
use piulink_macos_player::{
    bridge::{is_retryable_error, is_retryable_termination, MacPlatformBridge},
    config::{parse_cli_args, CliAction, PlayerConfig},
    gamestream::{
        authorize_device_access_with_pin, fetch_app_list_with_pin, fetch_companion_display_tabs,
        negotiate_stream_session, pair_and_pin_host, quit_remote_app_with_pin,
        sign_device_access_proof, switch_companion_display_tab, ClientIdentity,
    },
    ipc::{
        classify_display_switch_response, AutoFitStreamRequest, DisplayResponseDisposition,
        DisplayTabItem, IpcBridge, IpcCommand, TelemetryMessage,
    },
    keymap::{translate_and_remap_key, HotkeyKeyDecision, LocalHotkeyTracker, PlayerHotkey},
    microphone::MicrophoneController,
    native::{
        poll_gamepads, probe_native_capabilities, NativeWindow, EV_CLOSE, EV_FOCUS_LOST, EV_KEY,
        EV_MOUSE_ABS, EV_MOUSE_BUTTON, EV_MOUSE_REL, EV_RESIZED, EV_SCROLL, EV_SELECT_DISPLAY,
        EV_SET_ZOOM, EV_TOOLBAR, TOOLBAR_DISCONNECT, TOOLBAR_FULLSCREEN, TOOLBAR_HUD, TOOLBAR_IDR,
        TOOLBAR_MIC, TOOLBAR_MOUSE_CAPTURE, TOOLBAR_SHORTCUT_ALT_TAB, TOOLBAR_SHORTCUT_CAD,
        TOOLBAR_SHORTCUT_TASKMGR, TOOLBAR_SHORTCUT_WIN_D, TOOLBAR_VIEW_ONLY,
    },
    zoom::ViewportZoom,
};
use serde::Serialize;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProbeSummary {
    version: &'static str,
    native: piulink_macos_player::native::CodecProbeReport,
}

fn print_help() {
    println!(
        "PiuLink macOS Streaming Player {VERSION} (Pure Rust · VideoToolbox + CoreAudio + Cocoa)\n\
         \n\
         Usage:\n\
           PiuLinkStream stream [OPTIONS] <host[:port]> <app>\n\
           PiuLinkStream list <host[:port]>\n\
           PiuLinkStream quit <host[:port]>\n\
           PiuLinkStream pair <host[:port]> [--pin <PIN>]\n\
           PiuLinkStream --endpoint <host[:port]> [DIRECT OPTIONS]\n\
           PiuLinkStream --stdin-config [OVERRIDES]\n\
           PiuLinkStream --probe-codecs\n\
           PiuLinkStream --piulink-access-init\n\
           PiuLinkStream --piulink-access-sign <host_pin> <nonce> <stream_pin>\n\
         \n\
         Options:\n\
           --resolution <WxH>          Stream resolution (default: 1280x720)\n\
           --fps <N>                   Target FPS (default: 60)\n\
           --bitrate <kbps>            Target bitrate in kbps (default: 15000)\n\
           --video-codec <codec>       auto | h264 | hevc | av1 (default: auto)\n\
           --audio-config <cfg>        stereo | 5.1-surround | 7.1-surround\n\
           --display-mode <mode>       windowed | fullscreen | borderless\n\
           --hdr / --no-hdr            Toggle 10-bit HDR negotiation\n\
           --yuv444 / --no-yuv444      Toggle 4:4:4 chroma negotiation\n\
           --absolute-mouse            Absolute desktop cursor mode (default)\n\
           --no-absolute-mouse         Relative captured mouse mode\n\
           --key-map <spec>            Hardware key remapping spec (e.g. 91=162,162=91)\n\
           --performance-overlay       Show live FPS/RTT HUD overlay\n\
           --headless                  Run without opening a Cocoa window\n\
           --headless-frames <N>       Headless mode: exit 0 after decoding N frames\n\
           --json-stats                Print structured JSON session stats on exit\n\
           --ipc-socket <path>         Unix socket for telemetry/control IPC\n\
           -v, -V, --version           Print version\n\
           -h, --help                  Show this help\n\
         \n\
         Hotkeys:\n\
           Ctrl+Alt+Shift+Q            Quit stream\n\
           Ctrl+Alt+Shift+S            Toggle stats HUD overlay\n\
           Ctrl+Cmd+F / Ctrl+Alt+Shift+F  Toggle fullscreen\n\
           Ctrl+Alt+Shift+Z            Toggle relative mouse capture\n\
           Ctrl+Alt+Shift+1..9         Switch remote display 1..9\n\
           Ctrl+Alt+Shift+= / - / 0    Viewport zoom in / out / reset (100%)"
    );
}

fn format_simple_hud_text(
    bridge: &MacPlatformBridge,
    cfg: &PlayerConfig,
    fps: f64,
    mbps: f64,
    rtt_ms: i32,
) -> String {
    let (w, h) = bridge.dimensions();
    let codec = bridge.codec_short();
    format!(
        "{codec} · {w}×{h} · {fps:.0}/{} FPS · {mbps:.1} Mbps · RTT {rtt_ms} ms",
        cfg.fps
    )
}

fn format_hud_text(
    bridge: &MacPlatformBridge,
    cfg: &PlayerConfig,
    fps: f64,
    mbps: f64,
    rtt_ms: i32,
    mouse_captured: bool,
) -> String {
    let (w, h) = bridge.dimensions();
    let codec = bridge.codec_short();
    let host_ms = bridge.host_latency_ms();
    let dec_ms = bridge.decode_time_ms();
    let frames = bridge.frames_decoded();
    let errs = bridge.decode_errors();
    let audio = bridge.audio_packets_played();
    let target_mbps = cfg.bitrate_kbps as f64 / 1000.0;
    let mouse_label = if mouse_captured { "锁定鼠标" } else { "桌面鼠标" };
    format!(
        "视频  {} · {}×{} · {:.1}/{} FPS\n网络  {:.1} Mbps (目标 {:.0}M) · RTT {} ms · 音频 {}\n延迟  编码 {:.1}ms · 解码 {:.2}ms · 帧 {} (丢 {}) · {}",
        codec, w, h, fps, cfg.fps,
        mbps, target_mbps, rtt_ms, audio,
        host_ms, dec_ms, frames, errs, mouse_label
    )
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
            // Tailscale / CGNAT (100.64.0.0/10) and Clash/Surge TUN (198.18.0.0/15)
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

fn startup_bitrate_policy(enabled: Option<&str>, mode: Option<&str>) -> Option<i32> {
    // Preserve the standalone CLI's explicit target when not launched by the app.
    if enabled != Some("1") {
        return None;
    }
    match mode {
        Some("manual" | "fixed") => None,
        Some("quality") => Some(1),
        Some("stable" | "smooth") => Some(2),
        _ => Some(0),
    }
}

fn apply_stick_deadzone(x: i16, y: i16, percent: u8) -> (i16, i16) {
    if percent == 0 {
        return (x, y);
    }
    // Radial deadzone retains diagonal direction and continuous motion at the edge.
    let radius = f32::from(x).hypot(f32::from(y));
    let threshold = f32::from(i16::MAX) * f32::from(percent.min(50)) / 100.0;
    if radius <= threshold {
        return (0, 0);
    }
    if radius >= f32::from(i16::MAX) {
        return (x, y);
    }
    let gain = (radius - threshold) / radius * f32::from(i16::MAX)
        / (f32::from(i16::MAX) - threshold);
    ((f32::from(x) * gain).round() as i16, (f32::from(y) * gain).round() as i16)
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
        video_capabilities: 0x01,
        color_space: 1,
        color_range: i32::from(!cfg.hdr && cfg.color_range.trim().eq_ignore_ascii_case("full")),
    }
}

fn send_shortcut_chord(modifiers: i32, keycode: i32) {
    let vk = keycode as i16;
    let mods = modifiers as i8;
    struct ModifierCleanupGuard {
        mods: i8,
        vk: i16,
        disarmed: bool,
    }
    impl Drop for ModifierCleanupGuard {
        fn drop(&mut self) {
            if !self.disarmed {
                session::send_keyboard_input(self.vk, 0x04, 0, 0);
                for (bit, mod_vk) in [(0x08i8, 0x5Bi16), (0x04, 0xA4), (0x01, 0xA0), (0x02, 0xA2)] {
                    if (self.mods & bit) != 0 {
                        session::send_keyboard_input((0x8000u16 as i16) | mod_vk, 0x04, 0, 0);
                    }
                }
            }
        }
    }
    let mut guard = ModifierCleanupGuard {
        mods,
        vk,
        disarmed: false,
    };
    session::send_keyboard_input(vk, 0x03, mods, 0);
    thread::sleep(Duration::from_millis(25));
    session::send_keyboard_input(vk, 0x04, 0, 0);
    for (bit, mod_vk) in [(0x08i8, 0x5Bi16), (0x04, 0xA4), (0x01, 0xA0), (0x02, 0xA2)] {
        if (mods & bit) != 0 {
            session::send_keyboard_input((0x8000u16 as i16) | mod_vk, 0x04, 0, 0);
        }
    }
    guard.disarmed = true;
}

fn apply_viewport_zoom(
    current: &mut ViewportZoom,
    next: ViewportZoom,
    win: &NativeWindow,
    explicit_reset: bool,
) {
    if *current == next {
        if explicit_reset {
            win.show_toast("画面缩放 · 当前已是 100%", 1.4);
        }
        return;
    }
    *current = next;
    win.set_zoom_percent(next.percent());
    if next.is_zoomed() {
        win.show_toast(&format!("画面缩放 · {}", next.label()), 1.6);
    } else {
        win.show_toast("画面缩放 · 已重置为 100%", 1.6);
    }
}

fn format_toolbar_status(width: u32, height: u32, fps: u16, view_only: bool) -> String {
    if view_only {
        format!("{width}×{height}@{fps} · 只看")
    } else {
        format!("{width}×{height}@{fps}")
    }
}

fn run_session(mut cfg: PlayerConfig) -> ExitCode {
    let mut ipc = cfg
        .ipc_socket
        .as_deref()
        .and_then(|p| match IpcBridge::connect(p) {
            Ok(b) => Some(b),
            Err(err) => {
                eprintln!(
                    "PiuLinkStream: warning: failed to connect IPC socket {}: {err}",
                    p.display()
                );
                None
            }
        });

    let window = if cfg.headless {
        None
    } else {
        match NativeWindow::open(
            &cfg.window_title(),
            cfg.width,
            cfg.height,
            cfg.is_fullscreen(),
            cfg.desktop_mouse_mode,
            cfg.keep_awake,
        ) {
            Ok(win) => Some(win),
            Err(err) => {
                eprintln!("PiuLinkStream: failed to open macOS window: {err}");
                return ExitCode::FAILURE;
            }
        }
    };

    let win_handle = window.as_ref().map_or(0, NativeWindow::raw_handle);
    let bridge = Arc::new(MacPlatformBridge::new(cfg.headless, win_handle));
    bridge.set_presentation_options(cfg.vsync, cfg.frame_pacing);
    struct WindowHandleGuard(Arc<MacPlatformBridge>);
    impl Drop for WindowHandleGuard {
        fn drop(&mut self) {
            self.0.clear_window_handle();
        }
    }
    let _window_guard = WindowHandleGuard(Arc::clone(&bridge));
    if !register_platform_bridge(
        Arc::clone(&bridge) as Arc<dyn piulink_client_engine::platform::ClientPlatformBridge>,
    ) {
        eprintln!("PiuLinkStream: failed to register platform bridge");
        return ExitCode::FAILURE;
    }

    let mut mic = MicrophoneController::from_env(
        cfg.target_host(),
        cfg.session_id.clone(),
        cfg.host_pin.clone(),
    );
    let mut last_mic_snapshot = mic.snapshot();

    if let Some(ref mut ipc_bridge) = ipc {
        ipc_bridge.send_telemetry(&TelemetryMessage {
            protocol_version: 1,
            phase: "connecting".to_string(),
            first_frame: false,
            fps: 0.0,
            received_mbps: 0.0,
            decoded_frames: 0,
            audio_packets: 0,
            rtt_ms: 0,
            session_id: cfg.session_id.clone(),
            auto_fit_stream: None,
            select_display: None,
            mic_available: Some(last_mic_snapshot.available),
            mic_state: Some(last_mic_snapshot.state.clone()),
            mic_detail: Some(last_mic_snapshot.detail.clone()),
        });
    }

    let policy = startup_bitrate_policy(
        std::env::var("PIULINK_AUTO_BITRATE").ok().as_deref(),
        std::env::var("PIULINK_AUTO_BITRATE_MODE").ok().as_deref(),
    );
    let gamepad_deadzone = std::env::var("PIULINK_GAMEPAD_DEADZONE")
        .ok()
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(0);
    let start_rc = session::start_connection_with_bitrate(build_start_params(&cfg), policy);
    if start_rc != 0 {
        let snap = bridge.snapshot(0);
        if cfg.json_stats {
            if let Ok(json) = serde_json::to_string_pretty(&snap) {
                println!("{json}");
            }
        }
        eprintln!(
            "PiuLinkStream: start_connection failed with code {start_rc} (stage: {})",
            snap.last_stage
        );
        return if is_retryable_error(start_rc) {
            ExitCode::from(10)
        } else {
            ExitCode::FAILURE
        };
    }

    let started = Instant::now();
    let timeout = Duration::from_secs(cfg.timeout_secs.max(1));
    let mut hud_mode: u8 = if cfg.show_performance_overlay { 1 } else { 0 };
    let mut view_only = false;
    let mut muted = false;
    let mut local_cursor = true;
    let mut viewport_zoom = ViewportZoom::default();
    let mut held_keys: std::collections::HashSet<i16> = std::collections::HashSet::new();
    let mut local_hotkeys = LocalHotkeyTracker::default();
    let mut key_mapping = cfg
        .key_map
        .as_deref()
        .map(KeyMappingTable::from_spec)
        .unwrap_or_default();
    let mut held_mouse_buttons: std::collections::HashSet<i8> = std::collections::HashSet::new();
    let mut last_fps_tick = Instant::now();
    let mut last_fps_frames = 0u64;
    let mut last_video_bytes = 0u64;
    let mut measured_fps = 0.0f64;
    let mut measured_mbps = 0.0f64;
    let mut first_frame_sent = false;
    let mut host_cursor_hidden_sent = false;
    let mut last_cursor_shape = 0i32;
    let mut last_ipc_tick = Instant::now();
    let mut pending_auto_fit: Option<(AutoFitStreamRequest, Instant)> = None;
    let mut last_sent_auto_fit: Option<AutoFitStreamRequest> = None;
    let mut displays: Vec<DisplayTabItem> = Vec::new();
    let mut pending_display_switch: Option<(u32, u64, Instant)> = None;
    let mut next_display_switch_req_id: u64 = 1;
    let mut last_completed_display_switch_req_id: u64 = 0;
    let mut exit_code = ExitCode::SUCCESS;

    enum StandaloneDisplayOutcome {
        Initial(Vec<DisplayTabItem>),
        Switched {
            req_id: u64,
            result: Result<Vec<DisplayTabItem>, String>,
        },
    }
    let (standalone_disp_tx, standalone_disp_rx) =
        std::sync::mpsc::channel::<StandaloneDisplayOutcome>();
    if ipc.is_none() && window.is_some() {
        let cfg_init = cfg.clone();
        let tx_init = standalone_disp_tx.clone();
        thread::spawn(move || {
            if let Ok(tabs) = fetch_companion_display_tabs(&cfg_init, Duration::from_secs(4)) {
                if !tabs.is_empty() {
                    let _ = tx_init.send(StandaloneDisplayOutcome::Initial(tabs));
                }
            }
        });
    }

    if cfg.content_adaptive {
        let _ = session::send_piulink_control(3, 1);
    }

    // In desktop mouse mode, hide the remote host cursor so only the pixel-aligned Mac cursor is drawn.
    if let Some(ref win) = window {
        win.set_toolbar_status(&format_toolbar_status(
            cfg.width, cfg.height, cfg.fps, view_only,
        ));
        win.set_mic_state(
            last_mic_snapshot.toolbar_state_code(),
            last_mic_snapshot.available,
        );
        win.set_capture_system_keys(&cfg.capture_system_keys);
        win.set_cursor_style(local_cursor, cfg.cursor_scale_percent);
        if win.is_desktop_mouse_mode() {
            let _ = session::send_piulink_control(2, 1);
            host_cursor_hidden_sent = true;
        }
    }

    loop {
        if let Some(code) = bridge.terminated_code() {
            if code != 0 {
                eprintln!("PiuLinkStream: session terminated with code {code}");
                exit_code = if is_retryable_termination(code) {
                    ExitCode::from(10)
                } else {
                    ExitCode::FAILURE
                };
            }
            break;
        }

        if let Some(ref mut ipc_bridge) = ipc {
            let mut stop_requested = false;
            for cmd in ipc_bridge.poll_commands() {
                match cmd {
                    IpcCommand::SetBitrateKbps(kbps) => {
                        cfg.bitrate_kbps = kbps as u32;
                        let _ = session::send_piulink_control(1, kbps);
                    }
                    IpcCommand::SetDisplay(idx) => {
                        pending_display_switch = None;
                        session::request_idr();
                        if idx >= 0 && (idx as usize) < displays.len() {
                            for (i, d) in displays.iter_mut().enumerate() {
                                d.current = i == idx as usize;
                            }
                            if let Some(ref win) = window {
                                win.set_displays(&displays, None);
                                win.show_toast(
                                    &format!("已切换至「{}」", displays[idx as usize].title),
                                    1.8,
                                );
                            }
                        } else if ipc.is_none() && idx >= 0 {
                            let cfg_sw = cfg.clone();
                            let tx_sw = standalone_disp_tx.clone();
                            let target_idx = idx as u32;
                            let req_id = next_display_switch_req_id;
                            next_display_switch_req_id = next_display_switch_req_id.wrapping_add(1).max(1);
                            pending_display_switch = Some((target_idx, req_id, Instant::now()));
                            thread::spawn(move || {
                                let res = switch_companion_display_tab(
                                    &cfg_sw,
                                    target_idx,
                                    "",
                                    Duration::from_secs(6),
                                )
                                .map_err(|e| e.to_string());
                                let _ = tx_sw.send(StandaloneDisplayOutcome::Switched {
                                    req_id,
                                    result: res,
                                });
                            });
                        }
                    }
                    IpcCommand::SetDisplays {
                        displays: mut next_displays,
                        switched,
                        request_id,
                        error,
                    } => {
                        let disposition = classify_display_switch_response(
                            pending_display_switch.map(|(_, rid, _)| rid),
                            last_completed_display_switch_req_id,
                            request_id,
                            switched || error.is_some(),
                        );
                        if disposition == DisplayResponseDisposition::IgnoreStale {
                            continue;
                        }
                        if disposition == DisplayResponseDisposition::ApplyClearPending {
                            if let Some(rid) = request_id {
                                last_completed_display_switch_req_id =
                                    last_completed_display_switch_req_id.max(rid);
                            }
                            pending_display_switch = None;
                        }
                        for (i, item) in next_displays.iter_mut().enumerate() {
                            item.index = i as u32;
                        }
                        displays = next_displays;
                        if let Some(ref win) = window {
                            win.set_displays(
                                &displays,
                                pending_display_switch.map(|(p, _, _)| p),
                            );
                            if disposition == DisplayResponseDisposition::ApplyClearPending {
                                if let Some(err_msg) = error {
                                    win.show_toast(&format!("切屏未完成：{err_msg}"), 2.4);
                                } else if switched {
                                    session::request_idr();
                                    if let Some(cur) = displays.iter().find(|d| d.current) {
                                        win.show_toast(&format!("已切换至「{}」", cur.title), 1.8);
                                    }
                                }
                            }
                        }
                    }
                    IpcCommand::SetDisplayFailed { request_id, error } => {
                        let disposition = classify_display_switch_response(
                            pending_display_switch.map(|(_, rid, _)| rid),
                            last_completed_display_switch_req_id,
                            request_id,
                            true,
                        );
                        if disposition != DisplayResponseDisposition::ApplyClearPending {
                            continue;
                        }
                        if let Some(rid) = request_id {
                            last_completed_display_switch_req_id =
                                last_completed_display_switch_req_id.max(rid);
                        }
                        pending_display_switch = None;
                        if let Some(ref win) = window {
                            win.set_displays(&displays, None);
                            win.show_toast(&format!("切屏失败：{error}"), 2.4);
                        }
                    }
                    IpcCommand::SetMode { width, height, fps } => {
                        cfg.width = width;
                        cfg.height = height;
                        cfg.fps = fps as u16;
                        session::request_idr();
                        if let Some(ref win) = window {
                            win.set_toolbar_status(&format_toolbar_status(
                                cfg.width, cfg.height, cfg.fps, view_only,
                            ));
                        }
                    }
                    IpcCommand::SetZoom(percent) => {
                        let next = ViewportZoom::snap_percent(percent);
                        if let Some(ref win) = window {
                            apply_viewport_zoom(&mut viewport_zoom, next, win, false);
                        } else {
                            viewport_zoom = next;
                        }
                    }
                    IpcCommand::SetMuted(value) => {
                        muted = value;
                        bridge.set_audio_muted(muted);
                    }
                    IpcCommand::SetFullscreen(value) => {
                        if let Some(ref win) = window { win.set_fullscreen(value); }
                    }
                    IpcCommand::SetCompact(value) => {
                        if let Some(ref win) = window { win.set_compact(value); }
                    }
                    IpcCommand::SetLocalCursor(value) => {
                        local_cursor = value;
                        if let Some(ref win) = window {
                            win.set_cursor_style(local_cursor, cfg.cursor_scale_percent);
                        }
                    }
                    IpcCommand::SetCursorScale(value) => {
                        cfg.cursor_scale_percent = value;
                        if let Some(ref win) = window { win.set_cursor_style(local_cursor, value); }
                    }
                    IpcCommand::SetHud(mode) => {
                        hud_mode = mode;
                        if mode == 0 {
                            if let Some(ref win) = window { win.set_hud(None); }
                        }
                    }
                    IpcCommand::ToggleViewOnly | IpcCommand::SetViewOnly(_) => {
                        view_only = match cmd {
                            IpcCommand::SetViewOnly(value) => value,
                            _ => !view_only,
                        };
                        if view_only {
                            key_mapping.clear_held();
                            for vk in held_keys.drain() {
                                session::send_keyboard_input(vk, 0x04i8, 0, 0);
                            }
                            for btn in held_mouse_buttons.drain() {
                                session::send_mouse_button(0x08i8, btn);
                            }
                        }
                        if let Some(ref win) = window {
                            win.set_view_only(view_only);
                            win.set_toolbar_status(&format_toolbar_status(
                                cfg.width, cfg.height, cfg.fps, view_only,
                            ));
                        }
                    }
                    IpcCommand::ToggleMic => {
                        mic.toggle();
                    }
                    IpcCommand::SetMic(enable) => {
                        mic.set_enabled(enable);
                    }
                    IpcCommand::SendShortcut { modifiers, keycode } => {
                        if !view_only {
                            send_shortcut_chord(modifiers, keycode);
                        }
                    }
                    IpcCommand::Stop => stop_requested = true,
                }
            }
            if stop_requested {
                break;
            }
        }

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
                            "PiuLinkStream: timed out after {}s waiting for {} frames (got {})",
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

        while let Ok(outcome) = standalone_disp_rx.try_recv() {
            match outcome {
                StandaloneDisplayOutcome::Initial(mut tabs) => {
                    if displays.is_empty() {
                        for (i, item) in tabs.iter_mut().enumerate() {
                            item.index = i as u32;
                        }
                        displays = tabs;
                        if let Some(ref win) = window {
                            win.set_displays(
                                &displays,
                                pending_display_switch.map(|(p, _, _)| p),
                            );
                        }
                    }
                }
                StandaloneDisplayOutcome::Switched { req_id, result } => {
                    let disposition = classify_display_switch_response(
                        pending_display_switch.map(|(_, rid, _)| rid),
                        last_completed_display_switch_req_id,
                        Some(req_id),
                        true,
                    );
                    if disposition == DisplayResponseDisposition::IgnoreStale {
                        continue;
                    }
                    last_completed_display_switch_req_id =
                        last_completed_display_switch_req_id.max(req_id);
                    pending_display_switch = None;
                    match result {
                        Ok(mut tabs) => {
                            for (i, item) in tabs.iter_mut().enumerate() {
                                item.index = i as u32;
                            }
                            displays = tabs;
                            session::request_idr();
                            if let Some(ref win) = window {
                                win.set_displays(&displays, None);
                                if let Some(cur) = displays.iter().find(|d| d.current) {
                                    win.show_toast(&format!("已切换至「{}」", cur.title), 1.8);
                                }
                            }
                        }
                        Err(err) => {
                            if let Some(ref win) = window {
                                win.set_displays(&displays, None);
                                win.show_toast(&format!("切屏失败：{err}"), 2.4);
                            }
                        }
                    }
                }
            }
        }

        if pending_display_switch
            .is_some_and(|(_, _, since)| since.elapsed() >= Duration::from_secs(8))
        {
            if let Some((_, rid, _)) = pending_display_switch.take() {
                last_completed_display_switch_req_id =
                    last_completed_display_switch_req_id.max(rid);
            }
            if let Some(ref win) = window {
                win.set_displays(&displays, None);
                win.show_toast("切屏响应超时，已恢复当前屏幕状态", 2.2);
            }
        }

        let mut requested_display_index: Option<usize> = None;

        if let Some(ref win) = window {
            let mut quit = false;
            for ev in win.poll_events() {
                match ev.kind {
                    EV_CLOSE => quit = true,
                    EV_FOCUS_LOST => {
                        local_hotkeys.clear();
                        key_mapping.clear_held();
                        for vk in held_keys.drain() {
                            session::send_keyboard_input(vk, 0x04i8, 0, 0);
                        }
                        for btn in held_mouse_buttons.drain() {
                            session::send_mouse_button(0x08i8, btn);
                        }
                    }
                    EV_KEY => {
                        let keycode = ev.a as u16;
                        let is_down = ev.b != 0;
                        let mods = ev.c;
                        let is_repeat = ev.d != 0;
                        match local_hotkeys.on_key_event(keycode, is_down, mods, is_repeat) {
                            HotkeyKeyDecision::Trigger(hk) => {
                                match hk {
                                    PlayerHotkey::Quit => quit = true,
                                    PlayerHotkey::ToggleStats => {
                                        hud_mode = (hud_mode + 1) % 3;
                                        let rtt = current_rtt_ms();
                                        match hud_mode {
                                            1 => {
                                                let hud = format_simple_hud_text(&bridge, &cfg, measured_fps, measured_mbps, rtt);
                                                win.set_hud(Some(&hud));
                                                win.show_toast("性能浮层 · 简洁模式（再按切详细）", 2.0);
                                            }
                                            2 => {
                                                let hud = format_hud_text(&bridge, &cfg, measured_fps, measured_mbps, rtt, win.is_mouse_captured());
                                                win.set_hud(Some(&hud));
                                                win.show_toast("性能浮层 · 详细模式（全链路延迟）", 2.2);
                                            }
                                            _ => {
                                                win.set_hud(None);
                                                win.show_toast("性能浮层 · 已关闭", 1.8);
                                            }
                                        }
                                    }
                                    PlayerHotkey::ToggleFullscreen => {
                                        key_mapping.clear_held();
                                        for vk in held_keys.drain() {
                                            session::send_keyboard_input(vk, 0x04i8, 0, 0);
                                        }
                                        win.toggle_fullscreen();
                                    }
                                    PlayerHotkey::ToggleMouseCapture => {
                                        win.toggle_mouse_capture();
                                        let hide = win.is_desktop_mouse_mode();
                                        let _ = session::send_piulink_control(2, if hide { 1 } else { 0 });
                                        host_cursor_hidden_sent = hide;
                                        if hide {
                                            win.show_toast("已切换桌面直达鼠标", 2.0);
                                        }
                                    }
                                    PlayerHotkey::SelectDisplay(idx) => {
                                        requested_display_index = Some(idx as usize);
                                    }
                                    PlayerHotkey::ZoomIn => {
                                        let next = viewport_zoom.zoom_in();
                                        apply_viewport_zoom(&mut viewport_zoom, next, win, false);
                                    }
                                    PlayerHotkey::ZoomOut => {
                                        let next = viewport_zoom.zoom_out();
                                        apply_viewport_zoom(&mut viewport_zoom, next, win, false);
                                    }
                                    PlayerHotkey::ZoomReset => {
                                        let next = viewport_zoom.reset();
                                        apply_viewport_zoom(&mut viewport_zoom, next, win, true);
                                    }
                                }
                                continue;
                            }
                            HotkeyKeyDecision::Swallow => continue,
                            HotkeyKeyDecision::Forward => {}
                        }
                        if is_down {
                            if !view_only {
                                if let Some(ev) =
                                    translate_and_remap_key(&mut key_mapping, keycode, true, mods)
                                {
                                    held_keys.insert(ev.moonlight_vk);
                                    session::send_keyboard_input(
                                        ev.moonlight_vk,
                                        ev.action,
                                        ev.modifiers,
                                        ev.flags,
                                    );
                                }
                            }
                        } else if let Some(ev) =
                            translate_and_remap_key(&mut key_mapping, keycode, false, mods)
                        {
                            let was_held = held_keys.remove(&ev.moonlight_vk);
                            if !view_only || was_held {
                                session::send_keyboard_input(
                                    ev.moonlight_vk,
                                    ev.action,
                                    ev.modifiers,
                                    ev.flags,
                                );
                            }
                        }
                    }
                    EV_MOUSE_BUTTON => {
                        let button = ev.a as i8;
                        let is_down = ev.b != 0;
                        if is_down {
                            if !view_only {
                                held_mouse_buttons.insert(button);
                                session::send_mouse_button(0x07i8, button);
                            }
                        } else {
                            let was_held = held_mouse_buttons.remove(&button);
                            if !view_only || was_held {
                                session::send_mouse_button(0x08i8, button);
                            }
                        }
                    }
                    EV_MOUSE_ABS => {
                        if !view_only {
                            session::send_mouse_position(
                                ev.a as i16,
                                ev.b as i16,
                                ev.c as i16,
                                ev.d as i16,
                            );
                        }
                    }
                    EV_MOUSE_REL => {
                        if !view_only {
                            session::send_mouse_move(ev.a as i16, ev.b as i16);
                        }
                    }
                    EV_SCROLL => {
                        if !view_only {
                            if ev.b != 0 {
                                session::send_high_res_scroll(ev.b.clamp(-32000, 32000) as i16);
                            }
                            if ev.a != 0 {
                                session::send_high_res_hscroll(ev.a.clamp(-32000, 32000) as i16);
                            }
                        }
                    }
                    EV_RESIZED => {
                        let rw = (ev.a.max(0) as u32) & !1;
                        let rh = (ev.b.max(0) as u32) & !1;
                        let fullscreen = ev.c != 0;
                        if rw >= 320 && rh >= 240 {
                            pending_auto_fit = Some((
                                AutoFitStreamRequest {
                                    width: rw,
                                    height: rh,
                                    fullscreen,
                                },
                                Instant::now(),
                            ));
                        }
                    }
                    EV_TOOLBAR => match ev.a {
                        TOOLBAR_FULLSCREEN => win.toggle_fullscreen(),
                        TOOLBAR_MOUSE_CAPTURE => {
                            win.toggle_mouse_capture();
                            let hide = win.is_desktop_mouse_mode();
                            let _ = session::send_piulink_control(2, if hide { 1 } else { 0 });
                            host_cursor_hidden_sent = hide;
                        }
                        TOOLBAR_HUD => {
                            hud_mode = (hud_mode + 1) % 3;
                            let rtt = current_rtt_ms();
                            match hud_mode {
                                1 => {
                                    let hud = format_simple_hud_text(&bridge, &cfg, measured_fps, measured_mbps, rtt);
                                    win.set_hud(Some(&hud));
                                    win.show_toast("性能浮层 · 简洁模式（再按切详细）", 2.0);
                                }
                                2 => {
                                    let hud = format_hud_text(&bridge, &cfg, measured_fps, measured_mbps, rtt, win.is_mouse_captured());
                                    win.set_hud(Some(&hud));
                                    win.show_toast("性能浮层 · 详细模式（全链路延迟）", 2.2);
                                }
                                _ => {
                                    win.set_hud(None);
                                    win.show_toast("性能浮层 · 已关闭", 1.8);
                                }
                            }
                        }
                        TOOLBAR_IDR => {
                            session::request_idr();
                            win.show_toast("已请求刷新关键帧", 1.6);
                        }
                        TOOLBAR_DISCONNECT => quit = true,
                        TOOLBAR_VIEW_ONLY => {
                            view_only = !view_only;
                            if view_only {
                                key_mapping.clear_held();
                                for vk in held_keys.drain() {
                                    session::send_keyboard_input(vk, 0x04i8, 0, 0);
                                }
                                for btn in held_mouse_buttons.drain() {
                                    session::send_mouse_button(0x08i8, btn);
                                }
                            }
                            win.set_view_only(view_only);
                            win.show_toast(
                                if view_only {
                                    "只看模式 · 已开启（键鼠已暂停转发）"
                                } else {
                                    "只看模式 · 已关闭"
                                },
                                2.2,
                            );
                            let (bw, bh) = bridge.dimensions();
                            let w = if bw > 0 { bw as u32 } else { cfg.width };
                            let h = if bh > 0 { bh as u32 } else { cfg.height };
                            win.set_toolbar_status(&format_toolbar_status(
                                w, h, cfg.fps, view_only,
                            ));
                        }
                        TOOLBAR_SHORTCUT_CAD => {
                            if !view_only {
                                send_shortcut_chord(0x02 | 0x04, 0x2E); // Ctrl+Alt+Del
                            }
                        }
                        TOOLBAR_SHORTCUT_WIN_D => {
                            if !view_only {
                                send_shortcut_chord(0x08, 0x44); // Win+D
                            }
                        }
                        TOOLBAR_SHORTCUT_ALT_TAB => {
                            if !view_only {
                                send_shortcut_chord(0x04, 0x09); // Alt+Tab
                            }
                        }
                        TOOLBAR_SHORTCUT_TASKMGR => {
                            if !view_only {
                                send_shortcut_chord(0x02 | 0x01, 0x1B); // Ctrl+Shift+Esc
                            }
                        }
                        TOOLBAR_MIC => {
                            mic.toggle();
                        }
                        _ => {}
                    },
                    EV_SELECT_DISPLAY => {
                        if ev.a >= 0 {
                            requested_display_index = Some(ev.a as usize);
                        }
                    }
                    EV_SET_ZOOM => {
                        let next = ViewportZoom::snap_percent(ev.a.max(0) as u16);
                        apply_viewport_zoom(&mut viewport_zoom, next, win, !next.is_zoomed());
                    }
                    _ => {}
                }
            }
            if quit {
                break;
            }

            // Forward committed macOS Dictation / voice IME text via NSTextInputClient.
            for text in win.poll_text() {
                if !view_only && !text.is_empty() {
                    session::send_utf8_text(text.as_bytes());
                }
            }

            if let Some(target_idx) = requested_display_index {
                if !displays.is_empty() {
                    if target_idx >= displays.len() {
                        if displays.len() <= 1 {
                            win.show_toast("当前主机仅检测到 1 块屏幕", 1.6);
                        } else {
                            win.show_toast(
                                &format!("当前主机共有 {} 块屏幕", displays.len()),
                                1.6,
                            );
                        }
                    } else if displays[target_idx].current && pending_display_switch.is_none() {
                        win.show_toast(
                            &format!("当前已在「{}」", displays[target_idx].title),
                            1.4,
                        );
                    } else if pending_display_switch.map(|(p, _, _)| p) != Some(target_idx as u32) {
                        let target_id = displays[target_idx].id.clone();
                        let req_id = next_display_switch_req_id;
                        next_display_switch_req_id =
                            next_display_switch_req_id.wrapping_add(1).max(1);
                        pending_display_switch =
                            Some((target_idx as u32, req_id, Instant::now()));
                        win.set_displays(&displays, Some(target_idx as u32));
                        if let Some(ref mut ipc_bridge) = ipc {
                            ipc_bridge.send_select_display(target_idx as u32, &target_id, req_id);
                        } else {
                            let cfg_sw = cfg.clone();
                            let tx_sw = standalone_disp_tx.clone();
                            let idx_u32 = target_idx as u32;
                            thread::spawn(move || {
                                let res = switch_companion_display_tab(
                                    &cfg_sw,
                                    idx_u32,
                                    &target_id,
                                    Duration::from_secs(6),
                                )
                                .map_err(|e| e.to_string());
                                let _ = tx_sw.send(StandaloneDisplayOutcome::Switched {
                                    req_id,
                                    result: res,
                                });
                            });
                        }
                    }
                } else if let Some(ref mut ipc_bridge) = ipc {
                    let req_id = next_display_switch_req_id;
                    next_display_switch_req_id = next_display_switch_req_id.wrapping_add(1).max(1);
                    pending_display_switch = Some((target_idx as u32, req_id, Instant::now()));
                    ipc_bridge.send_select_display(target_idx as u32, "", req_id);
                } else {
                    let cfg_sw = cfg.clone();
                    let tx_sw = standalone_disp_tx.clone();
                    let idx_u32 = target_idx as u32;
                    let req_id = next_display_switch_req_id;
                    next_display_switch_req_id = next_display_switch_req_id.wrapping_add(1).max(1);
                    pending_display_switch = Some((idx_u32, req_id, Instant::now()));
                    thread::spawn(move || {
                        let res = switch_companion_display_tab(
                            &cfg_sw,
                            idx_u32,
                            "",
                            Duration::from_secs(6),
                        )
                        .map_err(|e| e.to_string());
                        let _ = tx_sw.send(StandaloneDisplayOutcome::Switched {
                            req_id,
                            result: res,
                        });
                    });
                }
            }

            let should_hide_host_cursor = local_cursor && win.is_desktop_mouse_mode();
            if should_hide_host_cursor != host_cursor_hidden_sent {
                let _ = session::send_piulink_control(
                    2,
                    if should_hide_host_cursor { 1 } else { 0 },
                );
                host_cursor_hidden_sent = should_hide_host_cursor;
            }

            let shape = session::get_piulink_ack(5);
            if shape >= 0 && shape != last_cursor_shape {
                last_cursor_shape = shape;
                win.set_cursor_shape(shape);
            }

            let focused = win.is_focused();
            if cfg.mute_on_focus_loss {
                bridge.set_audio_muted(muted || !focused);
            }

            // Poll connected macOS GameControllers
            if !view_only && (focused || cfg.background_gamepad) {
                for gp in poll_gamepads(cfg.swap_gamepad_buttons) {
                    if !cfg.multi_controller && gp.slot != 0 {
                        continue;
                    }
                    let active_mask = if cfg.multi_controller {
                        gp.active_mask
                    } else {
                        gp.active_mask & 0x1
                    };
                    let (lx, ly) = apply_stick_deadzone(gp.lx, gp.ly, gamepad_deadzone);
                    let (rx, ry) = apply_stick_deadzone(gp.rx, gp.ry, gamepad_deadzone);
                    session::send_multi_controller(
                        gp.slot,
                        active_mask,
                        gp.button_flags,
                        gp.lt,
                        gp.rt,
                        lx,
                        ly,
                        rx,
                        ry,
                    );
                }
            }
        }

        let now = Instant::now();
        let fps_elapsed = now.duration_since(last_fps_tick);
        if fps_elapsed >= Duration::from_secs(1) {
            let secs = fps_elapsed.as_secs_f64();
            let total = bridge.frames_decoded();
            let delta = total.saturating_sub(last_fps_frames);
            measured_fps = delta as f64 / secs;
            last_fps_frames = total;

            let cur_bytes = bridge.video_bytes();
            let delta_bytes = cur_bytes.saturating_sub(last_video_bytes);
            measured_mbps = (delta_bytes as f64 * 8.0) / (secs * 1_000_000.0);
            last_video_bytes = cur_bytes;
            last_fps_tick = now;

            if let Some(ref win) = window {
                let (bw, bh) = bridge.dimensions();
                let w = if bw > 0 { bw as u32 } else { cfg.width };
                let h = if bh > 0 { bh as u32 } else { cfg.height };
                win.set_toolbar_status(&format_toolbar_status(w, h, cfg.fps, view_only));
                if hud_mode == 1 {
                    let hud = format_simple_hud_text(&bridge, &cfg, measured_fps, measured_mbps, current_rtt_ms());
                    win.set_hud(Some(&hud));
                } else if hud_mode == 2 {
                    let hud = format_hud_text(
                        &bridge,
                        &cfg,
                        measured_fps,
                        measured_mbps,
                        current_rtt_ms(),
                        win.is_mouse_captured(),
                    );
                    win.set_hud(Some(&hud));
                }
            }
        }

        let cur_mic_snapshot = mic.snapshot();
        let mic_changed = cur_mic_snapshot != last_mic_snapshot;
        if mic_changed {
            if let Some(ref win) = window {
                win.set_mic_state(
                    cur_mic_snapshot.toolbar_state_code(),
                    cur_mic_snapshot.available,
                );
            }
            last_mic_snapshot = cur_mic_snapshot;
        }
        if let Some(toast) = mic.take_toast() {
            if let Some(ref win) = window {
                win.show_toast(&toast, 2.4);
            }
        }

        if let Some(ref mut ipc_bridge) = ipc {
            let decoded = bridge.frames_decoded();
            let send_first = !first_frame_sent && decoded > 0;
            let ready_auto_fit = pending_auto_fit
                .as_ref()
                .is_some_and(|(_, at)| now.duration_since(*at) >= Duration::from_millis(150))
                .then(|| pending_auto_fit.take().map(|(req, _)| req))
                .flatten()
                .filter(|req| last_sent_auto_fit.as_ref() != Some(req));
            if send_first
                || mic_changed
                || ready_auto_fit.is_some()
                || now.duration_since(last_ipc_tick) >= Duration::from_millis(500)
            {
                if send_first {
                    first_frame_sent = true;
                }
                if let Some(ref req) = ready_auto_fit {
                    last_sent_auto_fit = Some(req.clone());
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
                    received_mbps: measured_mbps,
                    decoded_frames: decoded,
                    audio_packets: bridge.audio_packets_played(),
                    rtt_ms: current_rtt_ms(),
                    session_id: cfg.session_id.clone(),
                    auto_fit_stream: ready_auto_fit,
                    select_display: None,
                    mic_available: Some(last_mic_snapshot.available),
                    mic_state: Some(last_mic_snapshot.state.clone()),
                    mic_detail: Some(last_mic_snapshot.detail.clone()),
                });
            }
        }

        let poll_sleep_ms = if window.is_some() { 2 } else { 4 };
        thread::sleep(Duration::from_millis(poll_sleep_ms));
    }

    mic.stop();
    let final_rtt_ms = current_rtt_ms();
    let pre_stop_snap = bridge.snapshot(final_rtt_ms);
    let control_alive = bridge.terminated_code().is_none() && pre_stop_snap.connection_started;
    if control_alive {
        // Release any lingering modifier keys on clean disconnect.
        for mod_vk in [0xA2i16, 0xA3, 0xA0, 0xA1, 0xA4, 0xA5, 0x5B, 0x5C] {
            session::send_keyboard_input((0x8000u16 as i16) | mod_vk, 0x04, 0, 0);
        }
        if host_cursor_hidden_sent {
            let _ = session::send_piulink_control(2, 0);
            thread::sleep(Duration::from_millis(20));
        }
    }
    session::stop_connection();
    // Capture a single final snapshot after stop_connection() so exit-code evaluation
    // and JSON stats always observe the exact same frame count (B465-02).
    let snap = bridge.snapshot(final_rtt_ms);

    if exit_code == ExitCode::SUCCESS {
        if let Some(target) = cfg.headless_frames {
            if snap.frames_decoded < target {
                eprintln!(
                    "PiuLinkStream: exited early before reaching headless frame target {target} (got {})",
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
                native: probe_native_capabilities(),
            };
            match serde_json::to_string_pretty(&summary) {
                Ok(json) => {
                    println!("{json}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("PiuLinkStream: failed to serialize probe: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Ok(CliAction::AccessInit) => match ClientIdentity::load_or_create() {
            Ok(id) => {
                println!("{}", id.fingerprint);
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("PiuLinkStream: access-init failed: {err}");
                ExitCode::FAILURE
            }
        },
        Ok(CliAction::AccessSign {
            host_pin,
            nonce,
            stream_pin,
        }) => match sign_device_access_proof(&host_pin, &nonce, &stream_pin) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("PiuLinkStream: access-sign failed: {err}");
                ExitCode::FAILURE
            }
        },
        Ok(CliAction::AccessAuthorize {
            target,
            request_approval,
            host_pin,
        }) => {
            let (host, port) = if let Some((h, p)) = target.rsplit_once(':') {
                if let Ok(port_num) = p.parse::<u16>() {
                    (h.trim_matches(['[', ']']).to_owned(), port_num)
                } else {
                    (target.trim_matches(['[', ']']).to_owned(), 48011)
                }
            } else {
                (target.trim_matches(['[', ']']).to_owned(), 48011)
            };
            let password = std::env::var("PIULINK_ACCESS_PASSWORD")
                .ok()
                .filter(|s| !s.is_empty());
            match authorize_device_access_with_pin(
                &host,
                port,
                password.as_deref(),
                request_approval,
                host_pin.as_deref(),
                Duration::from_secs(6),
            ) {
                Ok(val) => {
                    println!("{val}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("PiuLinkStream: access-authorize failed: {err:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Ok(CliAction::ListApps { target, host_pin }) => {
            match fetch_app_list_with_pin(&target, host_pin.as_deref(), Duration::from_secs(5)) {
                Ok(apps) => {
                    for app in apps {
                        println!("{}", app.title);
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("PiuLinkStream: list failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Ok(CliAction::QuitApp { target, host_pin }) => {
            match quit_remote_app_with_pin(&target, host_pin.as_deref(), Duration::from_secs(5)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("PiuLinkStream: quit failed: {err}");
                    ExitCode::FAILURE
                }
            }
        },
        Ok(CliAction::PairHost { target, pin }) => {
            match pair_and_pin_host(&target, pin.as_deref(), Duration::from_secs(6)) {
                Ok(host_pin) => {
                    eprintln!(
                        "PiuLinkStream: paired & pinned host {target} (fp: {}...)",
                        &host_pin[..16]
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("PiuLinkStream: pair failed: {err:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Ok(CliAction::StreamLaunch(mut cfg)) => {
            if let Err(err) = negotiate_stream_session(&mut cfg, Duration::from_secs(8)) {
                eprintln!("PiuLinkStream: failed to negotiate stream session: {err}");
                return ExitCode::FAILURE;
            }
            let quit_after = cfg.quit_after;
            let endpoint = cfg.endpoint.clone();
            let host_pin = cfg.host_pin.clone();
            let code = run_session(*cfg);
            if quit_after {
                let _ = quit_remote_app_with_pin(&endpoint, host_pin.as_deref(), Duration::from_secs(4));
            }
            code
        }
        Ok(CliAction::RunDirect(cfg)) => run_session(*cfg),
        Err(err) => {
            eprintln!("PiuLinkStream: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_policy_respects_fixed_and_app_modes() {
        assert_eq!(startup_bitrate_policy(None, None), None);
        assert_eq!(startup_bitrate_policy(Some("0"), Some("quality")), None);
        assert_eq!(startup_bitrate_policy(Some("1"), Some("fixed")), None);
        assert_eq!(startup_bitrate_policy(Some("1"), Some("balanced")), Some(0));
        assert_eq!(startup_bitrate_policy(Some("1"), Some("quality")), Some(1));
        assert_eq!(startup_bitrate_policy(Some("1"), Some("stable")), Some(2));
    }

    #[test]
    fn radial_deadzone_keeps_full_scale_and_direction() {
        assert_eq!(apply_stick_deadzone(1000, -1400, 7), (0, 0));
        assert_eq!(apply_stick_deadzone(1, -1, 0), (1, -1));
        assert_eq!(apply_stick_deadzone(i16::MIN, i16::MAX, 50), (i16::MIN, i16::MAX));
        let (x, y) = apply_stick_deadzone(1800, -1800, 7);
        assert!(x > 0 && x < 1800 && x == -y);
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
    fn build_start_params_honors_color_range_and_hdr() {
        let mut cfg = PlayerConfig::default();
        cfg.endpoint = "192.168.1.50:47989".into();

        cfg.color_range = "limited".into();
        cfg.hdr = false;
        assert_eq!(build_start_params(&cfg).color_range, 0);

        cfg.color_range = "full".into();
        cfg.hdr = false;
        assert_eq!(build_start_params(&cfg).color_range, 1);

        cfg.color_range = "full".into();
        cfg.hdr = true;
        assert_eq!(build_start_params(&cfg).color_range, 0);
    }
}
