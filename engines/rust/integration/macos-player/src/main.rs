use piulink_client_engine::{
    platform::register_platform_bridge,
    session::{self, StartParams},
};
use piulink_macos_player::{
    bridge::{is_retryable_error, is_retryable_termination, MacPlatformBridge},
    config::{parse_cli_args, CliAction, PlayerConfig},
    gamestream::{
        authorize_device_access, fetch_app_list, negotiate_stream_session, quit_remote_app,
        sign_device_access_proof, ClientIdentity,
    },
    ipc::{IpcBridge, IpcCommand, TelemetryMessage},
    keymap::{detect_hotkey, mac_keycode_to_moonlight_vk, PlayerHotkey},
    native::{
        poll_gamepads, probe_native_capabilities, NativeWindow, EV_CLOSE, EV_KEY, EV_MOUSE_ABS,
        EV_MOUSE_BUTTON, EV_MOUSE_REL, EV_SCROLL, EV_TOOLBAR, TOOLBAR_CTRL_ALT_DEL,
        TOOLBAR_DISCONNECT, TOOLBAR_FILE_TRANSFER, TOOLBAR_FULLSCREEN, TOOLBAR_HUD, TOOLBAR_IDR,
        TOOLBAR_LOCK_ON_DISCONNECT, TOOLBAR_MOUSE_CAPTURE, TOOLBAR_PRIVACY_SCREEN,
        TOOLBAR_SEND_CHORD,
    },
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
           Ctrl+Alt+Shift+F            Toggle fullscreen\n\
           Ctrl+Alt+Shift+Z            Toggle relative mouse capture"
    );
}

fn send_vk_chord(vk: u16, mods: i8) {
    let table: [(i8, u16); 4] = [
        (0x02, 0x11), // Ctrl
        (0x01, 0x10), // Shift
        (0x04, 0x12), // Alt
        (0x08, 0x5B), // Win
    ];
    let mut active: i8 = 0;
    for &(mask, mvk) in &table {
        if (mods & mask) != 0 {
            active |= mask;
            session::send_keyboard_input((0x8000u16 | mvk) as i16, 0x03, active, 0);
        }
    }
    let key = (0x8000u16 | (vk & 0xFF)) as i16;
    session::send_keyboard_input(key, 0x03, mods, 0);
    session::send_keyboard_input(key, 0x04, mods, 0);
    let mut rem = mods;
    for &(mask, mvk) in table.iter().rev() {
        if (mods & mask) != 0 {
            rem &= !mask;
            session::send_keyboard_input((0x8000u16 | mvk) as i16, 0x04, rem, 0);
        }
    }
}

fn format_hud_simple(
    bridge: &MacPlatformBridge,
    fps: f64,
    mbps: f64,
    rtt_ms: i32,
) -> String {
    let (w, h) = bridge.dimensions();
    format!("{w}×{h} @ {fps:.0} FPS · {mbps:.1} Mbps · RTT {rtt_ms} ms")
}

fn format_hud_detailed(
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
        "视频  {} · {}×{} · {:.1}/{} FPS\n网络  {:.1} Mbps (目标 {:.0}M) · RTT {} ms · 音频 {}\n延迟  编码 {:.1}ms · 解码 {:.2}ms · 帧 {} (丢 {}) · {} · 日志记录中",
        codec, w, h, fps, cfg.fps,
        mbps, target_mbps, rtt_ms, audio,
        host_ms, dec_ms, frames, errs, mouse_label
    )
}

fn append_mac_bounded_hud_log(
    bridge: &MacPlatformBridge,
    cfg: &PlayerConfig,
    fps: f64,
    mbps: f64,
    rtt_ms: i32,
) {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let path = std::path::PathBuf::from(home)
        .join("Library/Logs/PiuLink/stream-hud.jsonl");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let (w, h) = bridge.dimensions();
    let ts_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let line = serde_json::json!({
        "ts_ms": ts_ms,
        "level": "INFO",
        "event": "stream.hud.detailed_stats",
        "platform": "macos",
        "width": w,
        "height": h,
        "codec": bridge.codec_short(),
        "fps": (fps * 10.0).round() / 10.0,
        "bitrate_mbps": (mbps * 100.0).round() / 100.0,
        "target_bitrate_mbps": cfg.bitrate_kbps as f64 / 1000.0,
        "rtt_ms": rtt_ms,
        "host_ms": bridge.host_latency_ms(),
        "decode_ms": bridge.decode_time_ms(),
        "frames": bridge.frames_decoded(),
        "errors": bridge.decode_errors(),
    })
    .to_string();
    const MAX_BYTES: usize = 4 * 1024 * 1024;
    let mut payload = line.into_bytes();
    payload.push(b'\n');
    let cur = std::fs::metadata(&path).map(|m| m.len() as usize).unwrap_or(0);
    if cur + payload.len() <= MAX_BYTES {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            use std::io::Write;
            let _ = f.write_all(&payload);
        }
    } else if let Ok(existing) = std::fs::read(&path) {
        let keep = ((MAX_BYTES * 3) / 4).saturating_sub(payload.len());
        let tail = if existing.len() <= keep {
            &existing[..]
        } else {
            let start = existing.len() - keep;
            match existing[start..].iter().position(|&b| b == b'\n') {
                Some(off) => &existing[start + off + 1..],
                None => &[],
            }
        };
        let mut out = Vec::with_capacity(tail.len() + payload.len());
        out.extend_from_slice(tail);
        out.extend_from_slice(&payload);
        let _ = std::fs::write(&path, &out);
    }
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
        color_range: 0,
    }
}

fn run_session(cfg: PlayerConfig) -> ExitCode {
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

    let start_rc = session::start_connection(build_start_params(&cfg));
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
    // 0 = Off, 1 = Simple, 2 = Detailed (auto-logs detailed stats to bounded 4 MiB log)
    let mut hud_mode: u8 = if cfg.show_performance_overlay { 1 } else { 0 };
    let mut last_fps_tick = Instant::now();
    let mut last_fps_frames = 0u64;
    let mut last_video_bytes = 0u64;
    let mut measured_fps = 0.0f64;
    let mut measured_mbps = 0.0f64;
    let mut first_frame_sent = false;
    let mut host_cursor_hidden_sent = false;
    let mut last_cursor_shape = 0i32;
    let mut last_ipc_tick = Instant::now();
    let mut exit_code = ExitCode::SUCCESS;

    // In desktop mouse mode, hide the remote host cursor so only the pixel-aligned Mac cursor is drawn.
    if let Some(ref win) = window {
        if !win.is_mouse_captured() {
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
                        let _ = session::send_piulink_control(1, kbps);
                    }
                    IpcCommand::SetDisplay(_idx) => {}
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

        if let Some(ref win) = window {
            let mut quit = false;
            for ev in win.poll_events() {
                match ev.kind {
                    EV_CLOSE => quit = true,
                    EV_KEY => {
                        let keycode = ev.a as u16;
                        let is_down = ev.b != 0;
                        let mods = ev.c;
                        if is_down {
                            if let Some(hk) = detect_hotkey(keycode, mods) {
                                match hk {
                                    PlayerHotkey::Quit => quit = true,
                                    PlayerHotkey::ToggleStats => {
                                        hud_mode = (hud_mode + 1) % 3;
                                        match hud_mode {
                                            1 => {
                                                let hud = format_hud_simple(
                                                    &bridge,
                                                    measured_fps,
                                                    measured_mbps,
                                                    current_rtt_ms(),
                                                );
                                                win.set_hud(Some(&hud));
                                            }
                                            2 => {
                                                let hud = format_hud_detailed(
                                                    &bridge,
                                                    &cfg,
                                                    measured_fps,
                                                    measured_mbps,
                                                    current_rtt_ms(),
                                                    win.is_mouse_captured(),
                                                );
                                                win.set_hud(Some(&hud));
                                            }
                                            _ => win.set_hud(None),
                                        }
                                    }
                                    PlayerHotkey::ToggleFullscreen => win.toggle_fullscreen(),
                                    PlayerHotkey::ToggleMouseCapture => {
                                        win.toggle_mouse_capture();
                                        let hide = !win.is_mouse_captured();
                                        let _ = session::send_piulink_control(2, if hide { 1 } else { 0 });
                                        host_cursor_hidden_sent = hide;
                                    }
                                }
                                continue;
                            }
                        }
                        if let Some(vk) = mac_keycode_to_moonlight_vk(keycode) {
                            let action = if is_down { 0x03i8 } else { 0x04i8 };
                            session::send_keyboard_input(vk, action, mods as i8, 0);
                        }
                    }
                    EV_MOUSE_BUTTON => {
                        let button = ev.a as i8;
                        let action = if ev.b != 0 { 0x07i8 } else { 0x08i8 };
                        session::send_mouse_button(action, button);
                    }
                    EV_MOUSE_ABS => {
                        session::send_mouse_position(
                            ev.a as i16,
                            ev.b as i16,
                            ev.c as i16,
                            ev.d as i16,
                        );
                    }
                    EV_MOUSE_REL => {
                        session::send_mouse_move(ev.a as i16, ev.b as i16);
                    }
                    EV_SCROLL => {
                        if ev.b != 0 {
                            session::send_high_res_scroll(ev.b.clamp(-32000, 32000) as i16);
                        }
                        if ev.a != 0 {
                            session::send_high_res_hscroll(ev.a.clamp(-32000, 32000) as i16);
                        }
                    }
                    EV_TOOLBAR => match ev.a {
                        TOOLBAR_FULLSCREEN => win.toggle_fullscreen(),
                        TOOLBAR_MOUSE_CAPTURE => {
                            win.toggle_mouse_capture();
                            let hide = !win.is_mouse_captured();
                            let _ = session::send_piulink_control(2, if hide { 1 } else { 0 });
                            host_cursor_hidden_sent = hide;
                        }
                        TOOLBAR_HUD => {
                            hud_mode = (hud_mode + 1) % 3;
                            match hud_mode {
                                1 => {
                                    let hud = format_hud_simple(
                                        &bridge,
                                        measured_fps,
                                        measured_mbps,
                                        current_rtt_ms(),
                                    );
                                    win.set_hud(Some(&hud));
                                }
                                2 => {
                                    let hud = format_hud_detailed(
                                        &bridge,
                                        &cfg,
                                        measured_fps,
                                        measured_mbps,
                                        current_rtt_ms(),
                                        win.is_mouse_captured(),
                                    );
                                    win.set_hud(Some(&hud));
                                }
                                _ => win.set_hud(None),
                            }
                        }
                        TOOLBAR_IDR => {
                            session::request_idr();
                        }
                        TOOLBAR_DISCONNECT => quit = true,
                        TOOLBAR_PRIVACY_SCREEN => {
                            let _ = session::send_piulink_control(6, if ev.b != 0 { 1 } else { 0 });
                        }
                        TOOLBAR_LOCK_ON_DISCONNECT => {
                            let _ = session::send_piulink_control(7, if ev.b != 0 { 1 } else { 0 });
                        }
                        TOOLBAR_CTRL_ALT_DEL => {
                            send_vk_chord(0x2E, 0x06);
                        }
                        TOOLBAR_SEND_CHORD => {
                            if ev.b > 0 {
                                send_vk_chord(ev.b as u16, ev.c as i8);
                            }
                        }
                        TOOLBAR_FILE_TRANSFER => {
                            let _ = std::process::Command::new("/usr/bin/open")
                                .arg("piulink://file-transfer")
                                .spawn();
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            if quit {
                break;
            }

            let should_hide_host_cursor = !win.is_mouse_captured();
            if should_hide_host_cursor != host_cursor_hidden_sent {
                let _ = session::send_piulink_control(
                    2,
                    if should_hide_host_cursor { 1 } else { 0 },
                );
                host_cursor_hidden_sent = should_hide_host_cursor;
            }

            if host_cursor_hidden_sent {
                let shape = session::get_piulink_ack(5);
                if shape >= 0 && shape != last_cursor_shape {
                    last_cursor_shape = shape;
                    win.set_cursor_shape(shape);
                }
            }

            // Poll connected macOS GameControllers
            for gp in poll_gamepads(cfg.swap_gamepad_buttons) {
                session::send_multi_controller(
                    gp.slot,
                    gp.active_mask,
                    gp.button_flags,
                    gp.lt,
                    gp.rt,
                    gp.lx,
                    gp.ly,
                    gp.rx,
                    gp.ry,
                );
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

            if hud_mode != 0 {
                let rtt = current_rtt_ms();
                if let Some(ref win) = window {
                    let hud = if hud_mode == 2 {
                        append_mac_bounded_hud_log(&bridge, &cfg, measured_fps, measured_mbps, rtt);
                        format_hud_detailed(
                            &bridge,
                            &cfg,
                            measured_fps,
                            measured_mbps,
                            rtt,
                            win.is_mouse_captured(),
                        )
                    } else {
                        format_hud_simple(&bridge, measured_fps, measured_mbps, rtt)
                    };
                    win.set_hud(Some(&hud));
                }
            }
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

        thread::sleep(Duration::from_millis(4));
    }

    let snap = bridge.snapshot(current_rtt_ms());
    if host_cursor_hidden_sent {
        let _ = session::send_piulink_control(2, 0);
        thread::sleep(Duration::from_millis(20));
    }
    session::stop_connection();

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
            match authorize_device_access(
                &host,
                port,
                password.as_deref(),
                request_approval,
                Duration::from_secs(6),
            ) {
                Ok(val) => {
                    println!("{val}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("PiuLinkStream: access-authorize failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Ok(CliAction::ListApps { target }) => match fetch_app_list(&target, Duration::from_secs(5)) {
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
        },
        Ok(CliAction::QuitApp { target }) => match quit_remote_app(&target, Duration::from_secs(5)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("PiuLinkStream: quit failed: {err}");
                ExitCode::FAILURE
            }
        },
        Ok(CliAction::PairHost { target, pin }) => {
            // Ensure client TLS identity is initialized; PIN pairing is handled via Host companion / PiuLink UI
            match ClientIdentity::load_or_create() {
                Ok(id) => {
                    eprintln!(
                        "PiuLinkStream: client identity ready ({}) for target {target} (pin: {})",
                        &id.fingerprint[..16],
                        pin.as_deref().unwrap_or("none")
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("PiuLinkStream: pair init failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Ok(CliAction::StreamLaunch(mut cfg)) => {
            if let Err(err) = negotiate_stream_session(&mut cfg, Duration::from_secs(8)) {
                eprintln!("PiuLinkStream: failed to negotiate stream session: {err}");
                return ExitCode::FAILURE;
            }
            run_session(*cfg)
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
}
