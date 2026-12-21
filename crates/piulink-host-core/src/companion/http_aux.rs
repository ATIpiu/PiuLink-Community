use super::context::CompanionContext;
use super::http::write_json_response;
use super::inventory::utc_rfc3339_plus_secs;
use super::types::*;
use crate::clipboard::set_clipboard_text;
use crate::file_transfer::FileTransferPairResponse;
use crate::microphone::{MicrophoneOutput, MicrophoneSlotGuard, FRAME_BYTES};
use crate::ssh::SshManager;
use base64::Engine as _;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::net::IpAddr;
use std::sync::atomic::Ordering;

pub(super) fn handle_input_status_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    content_length: usize,
) -> std::io::Result<()> {
        if content_length > MAX_HTTP_BODY_BYTES {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }
        let parsed_val = if content_length > 0 {
            let mut buf = vec![0u8; content_length];
            reader.read_exact(&mut buf)?;
            let Ok(val) = serde_json::from_slice::<serde_json::Value>(&buf) else {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            };
            Some(val)
        } else {
            None
        };

        let action = parsed_val
            .as_ref()
            .and_then(|v| v.get("action").and_then(|a| a.as_str()))
            .unwrap_or("")
            .to_string();
        let capabilities_only = parsed_val
            .as_ref()
            .and_then(|v| v.get("capabilitiesOnly").and_then(|c| c.as_bool()))
            .unwrap_or(false);
        if let Some(val) = parsed_val {
            *ctx.last_input_status
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(val);
        }

        match action.as_str() {
            "virtualMicrophoneUse" => write_json_response(
                reader.into_inner(),
                200,
                &ctx.microphone_input_status_json(capabilities_only),
            ),
            "textFocus" => write_json_response(
                reader.into_inner(),
                200,
                &serde_json::json!({ "active": query_text_focus_active() }),
            ),
            "viewportCaret" | "viewportPointer" => {
                let (pointer, caret) = query_viewport_geometry();
                let point_json = |pt: Option<(f64, f64)>| match pt {
                    Some((x, y)) => serde_json::json!({ "x": x, "y": y }),
                    None => serde_json::Value::Null,
                };
                write_json_response(
                    reader.into_inner(),
                    200,
                    &serde_json::json!({
                        "pointer": point_json(pointer),
                        "caret": point_json(caret),
                    }),
                )
            }
            _ => write_json_response(
                reader.into_inner(),
                200,
                &serde_json::json!({"status": "accepted"}),
            ),
        }
}

fn normalize_screen_point(
    px: i32,
    py: i32,
    origin_x: i32,
    origin_y: i32,
    width: i32,
    height: i32,
) -> Option<(f64, f64)> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let nx = ((px - origin_x) as f64 / width as f64).clamp(0.0, 1.0);
    let ny = ((py - origin_y) as f64 / height as f64).clamp(0.0, 1.0);
    Some((nx, ny))
}

#[cfg(windows)]
fn query_text_focus_active() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GUITHREADINFO};
    let mut info: GUITHREADINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    let ok = unsafe { GetGUIThreadInfo(0, &mut info) };
    if ok == 0 {
        return false;
    }
    !info.hwndCaret.is_null()
}

#[cfg(not(windows))]
fn query_text_focus_active() -> bool {
    false
}

#[cfg(windows)]
fn query_viewport_geometry() -> (Option<(f64, f64)>, Option<(f64, f64)>) {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetGUIThreadInfo, GetSystemMetrics, GUITHREADINFO, SM_CXSCREEN,
        SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };

    let (origin_x, origin_y, width, height) = unsafe {
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw > 0 && vh > 0 {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                vw,
                vh,
            )
        } else {
            (0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN))
        }
    };

    let pointer = unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut pt) != 0 {
            normalize_screen_point(pt.x, pt.y, origin_x, origin_y, width, height)
        } else {
            None
        }
    };

    let caret = unsafe {
        let mut info: GUITHREADINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(0, &mut info) != 0 && !info.hwndCaret.is_null() {
            let mut pt = POINT {
                x: (info.rcCaret.left + info.rcCaret.right) / 2,
                y: (info.rcCaret.top + info.rcCaret.bottom) / 2,
            };
            if ClientToScreen(info.hwndCaret, &mut pt) != 0 {
                normalize_screen_point(pt.x, pt.y, origin_x, origin_y, width, height)
            } else {
                None
            }
        } else {
            None
        }
    };

    (pointer, caret)
}

#[cfg(not(windows))]
fn query_viewport_geometry() -> (Option<(f64, f64)>, Option<(f64, f64)>) {
    (None, None)
}

pub(super) fn handle_displays_microphone_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    method: &str,
    mut reader: BufReader<&mut S>,
    content_length: usize,
) -> std::io::Result<()> {
        if content_length > MAX_HTTP_BODY_BYTES {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }
        if method == "POST" && content_length > 0 {
            let mut buf = vec![0u8; content_length];
            reader.read_exact(&mut buf)?;
            let Ok(val) = serde_json::from_slice::<serde_json::Value>(&buf) else {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            };
            let requested = val
                .get("selectedBackend")
                .or_else(|| val.get("backend"))
                .and_then(|v| v.as_str());
            if let Some(backend) = requested {
                if backend.is_empty() || backend == "auto" {
                    *ctx.microphone_selected_backend
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                } else {
                    let supported_backends = ctx.resolved_microphone_backends();
                    if !supported_backends.iter().any(|b| b == backend) {
                        return write_json_response(
                            reader.into_inner(),
                            400,
                            &serde_json::json!({
                                "error": "unsupported_microphone_backend",
                                "supported": !supported_backends.is_empty(),
                                "active": ctx.microphone_active.load(Ordering::Acquire),
                                "backends": supported_backends,
                                "selectedBackend": serde_json::Value::Null,
                                "accepted": false,
                            }),
                        );
                    }
                    *ctx.microphone_selected_backend
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(backend.to_string());
                }
            }
        }
        write_json_response(reader.into_inner(), 200, &ctx.microphone_capability_json())
}

pub(super) fn handle_displays_clipboard_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    method: &str,
    mut reader: BufReader<&mut S>,
    content_length: usize,
) -> std::io::Result<()> {
        if content_length > MAX_CLIPBOARD_BODY_BYTES {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_clipboard"}),
            );
        }
        let parsed_val = if method == "POST" && content_length > 0 {
            let mut buf = vec![0u8; content_length];
            reader.read_exact(&mut buf)?;
            let Ok(val) = serde_json::from_slice::<serde_json::Value>(&buf) else {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_clipboard"}),
                );
            };
            Some(val)
        } else {
            None
        };

        let incoming_text = parsed_val
            .as_ref()
            .and_then(|v| v.get("text"))
            .and_then(|t| t.as_str());
        let expected_sequence = parsed_val
            .as_ref()
            .and_then(|v| v.get("sequence"))
            .and_then(|s| s.as_u64())
            .and_then(|s| u32::try_from(s).ok());

        if let Some(text) = incoming_text {
            if !is_valid_clipboard_text(text) {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_clipboard"}),
                );
            }
        }

        let mut state = ctx
            .clipboard_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut available = true;
        let mut privacy_blocked = false;

        let read_outcome = if let Some(reader) = &ctx.clipboard_reader {
            Some(reader())
        } else if ctx.allow_os_clipboard {
            Some(read_os_clipboard_with_privacy_check())
        } else {
            None
        };

        if let Some(read_res) = read_outcome {
            match read_res {
                Ok(ClipboardReadOutcome::PrivacyBlocked) => {
                    privacy_blocked = true;
                }
                Ok(ClipboardReadOutcome::Text(os_text)) => {
                    let filtered = os_text.filter(|t| is_valid_clipboard_text(t));
                    if filtered != state.text {
                        state.text = filtered;
                        state.sequence = state.sequence.saturating_add(1).max(1);
                        state.updated_at = utc_rfc3339_plus_secs(0);
                    }
                }
                Err(_) => {
                    available = false;
                }
            }
        }

        if let Some(text) = incoming_text {
            let sequence_matches =
                expected_sequence.is_none_or(|expected| expected == state.sequence);
            if sequence_matches {
                let write_res = if let Some(writer) = &ctx.clipboard_writer {
                    writer(text)
                } else if ctx.allow_os_clipboard {
                    set_clipboard_text(text)
                } else {
                    Ok(())
                };
                if let Err(err) = write_res {
                    return write_json_response(
                        reader.into_inner(),
                        503,
                        &serde_json::json!({
                            "error": "clipboard_unavailable",
                            "detail": err.to_string(),
                            "available": false,
                            "applied": false,
                            "accepted": false,
                            "sequence": state.sequence,
                            "updatedAt": state.updated_at,
                        }),
                    );
                }
                state.text = Some(text.to_string());
                state.sequence = state.sequence.saturating_add(1).max(1);
                state.updated_at = utc_rfc3339_plus_secs(0);
                return write_json_response(
                    reader.into_inner(),
                    200,
                    &serde_json::json!({
                        "status": "accepted",
                        "accepted": true,
                        "available": true,
                        "applied": true,
                        "privacyBlocked": false,
                        "sequence": state.sequence,
                        "text": serde_json::Value::Null,
                        "updatedAt": state.updated_at,
                    }),
                );
            }
        }

        let response_text = if privacy_blocked {
            None
        } else {
            state.text.as_deref()
        };
        write_json_response(
            reader.into_inner(),
            200,
            &serde_json::json!({
                "status": "accepted",
                "accepted": true,
                "available": available,
                "applied": false,
                "privacyBlocked": privacy_blocked,
                "sequence": state.sequence,
                "text": response_text,
                "updatedAt": state.updated_at,
            }),
        )
}

pub(super) fn handle_microphone_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    paired_tls: bool,
    headers: &HashMap<String, String>,
) -> std::io::Result<()> {
        if !paired_tls {
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "paired_tls_required"}),
            );
        }
        let session_id = headers
            .get("x-piulink-session")
            .and_then(|v| uuid::Uuid::parse_str(v).ok());
        let upgrade_ok = headers
            .get("upgrade")
            .is_some_and(|v| v == "piulink-microphone-v1")
            && headers
                .get("connection")
                .is_some_and(|v| v.split(',').any(|p| p.trim().eq_ignore_ascii_case("upgrade")))
            && session_id.is_some();
        if !upgrade_ok {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_microphone_request"}),
            );
        }
        let requested_backend = headers
            .get("x-piulink-microphone-backend")
            .map(|v| v.trim())
            .filter(|v| !v.is_empty());
        if let Some(backend) = requested_backend {
            if backend != "usbip" && backend != "wasapi" {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "unsupported_microphone_backend"}),
                );
            }
        }
        let Some(_slot) = MicrophoneSlotGuard::try_acquire(&ctx.microphone_active) else {
            return write_json_response(
                reader.into_inner(),
                409,
                &serde_json::json!({"error": "microphone_busy"}),
            );
        };
        let preferred_backend = requested_backend.map(str::to_string).or_else(|| {
            ctx.microphone_selected_backend
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        });
        let mut output = match MicrophoneOutput::open(preferred_backend.as_deref()) {
            Ok(out) => out,
            Err(err) => {
                eprintln!("[piulink-host] virtual microphone open failed: {err}");
                return write_json_response(
                    reader.into_inner(),
                    503,
                    &serde_json::json!({
                        "error": "virtual_microphone_unavailable",
                        "detail": err.to_string(),
                    }),
                );
            }
        };
        let active_backend = output.backend();
        *ctx.microphone_active_backend
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(active_backend.to_string());
        *ctx.microphone_active_usb_probe
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = output.usb_in_use_probe();

        struct ActiveMicCleanup<'a>(&'a CompanionContext);
        impl Drop for ActiveMicCleanup<'_> {
            fn drop(&mut self) {
                *self
                    .0
                    .microphone_active_backend
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                *self
                    .0
                    .microphone_active_usb_probe
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
        let _cleanup = ActiveMicCleanup(ctx);

        let encoded_name = base64::engine::general_purpose::STANDARD
            .encode(output.recording_device_name().as_bytes());
        let upgrade_resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Connection: Upgrade\r\n\
             Upgrade: piulink-microphone-v1\r\n\
             X-PiuLink-Microphone-Backend: {active_backend}\r\n\
             X-PiuLink-Input: {encoded_name}\r\n\r\n"
        );
        if reader.get_mut().write_all(upgrade_resp.as_bytes()).is_err()
            || reader.get_mut().flush().is_err()
        {
            return Ok(());
        }
        let _ = reader.get_mut().set_microphone_streaming_mode();
        let mut frame = [0u8; FRAME_BYTES];
        let mut frames_until_ack: u8 = 1;
        while reader.read_exact(&mut frame).is_ok() {
            if let Err(err) = output.write_frame(&frame) {
                eprintln!("[piulink-host] virtual microphone write failed: {err}");
                break;
            }
            frames_until_ack -= 1;
            if frames_until_ack == 0 {
                if reader.get_mut().write_all(&[1u8]).is_err()
                    || reader.get_mut().flush().is_err()
                {
                    break;
                }
                frames_until_ack = 5;
            }
        }
        Ok(())
}

#[cfg(test)]
fn is_loopback_host_header(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return false;
    }
    let bare = if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((addr, after)) = rest.split_once(']') else {
            return false;
        };
        if !after.is_empty()
            && !after
                .strip_prefix(':')
                .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        {
            return false;
        }
        addr
    } else if let Some((h, p)) = trimmed.rsplit_once(':') {
        if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) {
            h
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    bare.eq_ignore_ascii_case("localhost") || bare == "127.0.0.1" || bare == "::1"
}

#[cfg(test)]
fn is_allowed_loopback_caller(
    peer_ip: IpAddr,
    headers: &HashMap<String, String>,
) -> bool {
    if !canonical_peer_ip(peer_ip).is_loopback() {
        return false;
    }
    if let Some(host) = headers.get("host") {
        if !is_loopback_host_header(host) {
            return false;
        }
    }
    if headers.contains_key("origin") || headers.contains_key("referer") {
        return false;
    }
    if let Some(site) = headers.get("sec-fetch-site") {
        if !site.trim().eq_ignore_ascii_case("none") {
            return false;
        }
    }
    true
}

pub(super) fn handle_ssh_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    reader: BufReader<&mut S>,
    paired_tls: bool,
    _peer_ip: IpAddr,
    _headers: &HashMap<String, String>,
) -> std::io::Result<()> {
        // Never allow unauthenticated loopback access: P2P direct-invite tunnels
        // forward remote TCP 48011 streams to 127.0.0.1:48011.
        if !paired_tls {
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "paired_tls_required"}),
            );
        }
        let port = ctx
            .ssh
            .as_ref()
            .map(SshManager::configured_port)
            .unwrap_or(22);
        let username = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "user".to_string());
        write_json_response(
            reader.into_inner(),
            200,
            &serde_json::json!({"username": username, "port": port, "platform": "windows"}),
        )
}

pub(super) fn handle_ssh_authorize_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    content_length: usize,
    paired_tls: bool,
    _peer_ip: IpAddr,
    _headers: &HashMap<String, String>,
) -> std::io::Result<()> {
        // Never allow unauthenticated loopback access: P2P direct-invite tunnels
        // forward remote TCP 48011 streams to 127.0.0.1:48011.
        if !paired_tls {
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "paired_tls_required"}),
            );
        }
        if content_length < 16 || content_length > 4096 {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }
        let mut buf = vec![0u8; content_length];
        reader.read_exact(&mut buf)?;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SshAuthReq {
            public_key: String,
            device_name: String,
        }
        let Ok(req) = serde_json::from_slice::<SshAuthReq>(&buf) else {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        };
        let trimmed_name = req.device_name.trim();
        if trimmed_name.is_empty()
            || trimmed_name.len() > 80
            || trimmed_name.chars().any(char::is_control)
        {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }
        let Some(ssh_mgr) = &ctx.ssh else {
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "authorization_unavailable"}),
            );
        };
        match ssh_mgr.add_key(&req.public_key) {
            Ok(_) => {
                let username = std::env::var("USERNAME")
                    .or_else(|_| std::env::var("USER"))
                    .unwrap_or_else(|_| "user".to_string());
                write_json_response(
                    reader.into_inner(),
                    200,
                    &serde_json::json!({
                        "status": "authorized",
                        "username": username,
                        "port": ssh_mgr.configured_port(),
                        "platform": "windows"
                    }),
                )
            }
            Err(_) => write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            ),
        }
}

pub(super) fn handle_transfer_pair_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    content_length: usize,
    paired_tls: bool,
    peer_ip: IpAddr,
    peer_fp: Option<&str>,
) -> std::io::Result<()> {
        if !paired_tls {
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "pairing_unavailable"}),
            );
        }
        if content_length < 20 || content_length > 4096 {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }
        let mut buf = vec![0u8; content_length];
        reader.read_exact(&mut buf)?;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PairReq {
            transport: Option<String>,
            device_id: String,
            device_name: String,
            #[serde(default)]
            receiver_port: Option<i32>,
        }
        let Ok(req) = serde_json::from_slice::<PairReq>(&buf) else {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        };
        if req.transport.as_deref() != Some("tls-v2") {
            return write_json_response(
                reader.into_inner(),
                409,
                &serde_json::json!({"error": "transfer_update_required"}),
            );
        }
        let name = req.device_name.trim();
        let device_id = req.device_id.trim();
        let valid_device_id = (8..=128).contains(&device_id.len())
            && device_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        if !valid_device_id
            || name.is_empty()
            || name.len() > 80
            || name.chars().any(char::is_control)
            || req.receiver_port.is_some_and(|p| !(1..=65535).contains(&p))
        {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }
        let Some(ft) = &ctx.file_transfer else {
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "pairing_unavailable"}),
            );
        };
        match ft.load_or_create() {
            Ok(cfg) => {
                let peer_ip_str = canonical_peer_ip(peer_ip).to_string();
                let requested_port = req.receiver_port.map(|p| p as u16);
                let (final_cfg, effective_port) = if let Some(fp) = peer_fp {
                    match ft.register_paired_peer(
                        req.device_id.trim().to_string(),
                        name.to_string(),
                        peer_ip_str,
                        requested_port,
                        fp.to_string(),
                        cfg.token.clone(),
                    ) {
                        Ok(res) => res,
                        Err(err) => {
                            return write_json_response(
                                reader.into_inner(),
                                503,
                                &serde_json::json!({
                                    "error": "pairing_failed",
                                    "detail": err.to_string(),
                                }),
                            );
                        }
                    }
                } else {
                    (cfg, requested_port)
                };
                let response = FileTransferPairResponse::ready(
                    &final_cfg,
                    ctx.host_fingerprint.clone(),
                    effective_port,
                );
                let response_json = serde_json::to_value(&response).unwrap_or_default();
                write_json_response(reader.into_inner(), 200, &response_json)
            }
            Err(err) => write_json_response(
                reader.into_inner(),
                503,
                &serde_json::json!({
                    "error": "pairing_failed",
                    "detail": err.to_string(),
                }),
            ),
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_transfer::FileTransferManager;
    use std::io::Cursor;
    use std::net::{Ipv4Addr, Ipv6Addr};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    struct MockStream {
        reader: Cursor<Vec<u8>>,
        written: Vec<u8>,
    }

    impl MockStream {
        fn new(body: &[u8]) -> Self {
            Self {
                reader: Cursor::new(body.to_vec()),
                written: Vec::new(),
            }
        }

        fn parse_response(&self) -> (u16, serde_json::Value) {
            let text = String::from_utf8_lossy(&self.written);
            let (head, body) = text
                .split_once("\r\n\r\n")
                .expect("HTTP response should contain header/body separator");
            let status: u16 = head
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|s| s.parse().ok())
                .expect("HTTP status line should contain numeric status");
            let json = serde_json::from_str(body).expect("response body should be valid JSON");
            (status, json)
        }
    }

    impl Read for MockStream {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.reader.read(buf)
        }
    }

    impl Write for MockStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl TerminalHttpStream for MockStream {
        fn set_terminal_streaming_mode(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, AtomicOrdering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "piulink-http-aux-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn loopback_host_header_accepts_only_loopback_hosts() {
        for valid in [
            "localhost",
            "LOCALHOST",
            "localhost:48011",
            "127.0.0.1",
            "127.0.0.1:48011",
            "[::1]",
            "[::1]:48011",
            " 127.0.0.1:8080 ",
        ] {
            assert!(is_loopback_host_header(valid), "expected valid: {valid:?}");
        }
        for invalid in [
            "",
            "   ",
            "evil.example",
            "evil.example:48011",
            "localhost.evil.com",
            "127.0.0.1.evil.com",
            "[::1",
            "[::1]extra",
            "[::1]:abc",
            "127.0.0.1:abc",
            "127.0.0.2",
            "0.0.0.0",
        ] {
            assert!(
                !is_loopback_host_header(invalid),
                "expected invalid: {invalid:?}"
            );
        }
    }

    #[test]
    fn allowed_loopback_caller_blocks_browser_csrf_and_rebinding() {
        let lo_v4 = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let lo_v6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
        let mapped_lo = IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped());
        let lan_ip = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10));

        // Valid loopback CLI callers without Origin/Referer.
        let mut h_cli = HashMap::new();
        assert!(is_allowed_loopback_caller(lo_v4, &h_cli));
        assert!(is_allowed_loopback_caller(lo_v6, &h_cli));
        assert!(is_allowed_loopback_caller(mapped_lo, &h_cli));
        h_cli.insert("host".to_string(), "127.0.0.1:48011".to_string());
        assert!(is_allowed_loopback_caller(lo_v4, &h_cli));

        // Allow Sec-Fetch-Site: none (case-insensitive, trimmed).
        let mut h_none = h_cli.clone();
        h_none.insert("sec-fetch-site".to_string(), " None ".to_string());
        assert!(is_allowed_loopback_caller(lo_v4, &h_none));

        // Block non-loopback peer IP.
        assert!(!is_allowed_loopback_caller(lan_ip, &h_cli));

        // Block DNS-rebinding Host header.
        let mut h_rebind = HashMap::new();
        h_rebind.insert("host".to_string(), "attacker.example:48011".to_string());
        assert!(!is_allowed_loopback_caller(lo_v4, &h_rebind));

        // Block Origin header.
        let mut h_origin = h_cli.clone();
        h_origin.insert("origin".to_string(), "http://attacker.example".to_string());
        assert!(!is_allowed_loopback_caller(lo_v4, &h_origin));

        // Block Referer header.
        let mut h_referer = h_cli.clone();
        h_referer.insert(
            "referer".to_string(),
            "http://attacker.example/page".to_string(),
        );
        assert!(!is_allowed_loopback_caller(lo_v4, &h_referer));

        // Block Sec-Fetch-Site: cross-site (and same-site / same-origin).
        for site in ["cross-site", "same-site", "same-origin"] {
            let mut h_site = h_cli.clone();
            h_site.insert("sec-fetch-site".to_string(), site.to_string());
            assert!(
                !is_allowed_loopback_caller(lo_v4, &h_site),
                "expected blocked Sec-Fetch-Site: {site}"
            );
        }
    }

    #[test]
    fn transfer_pair_validates_device_id_length_and_charset() {
        let dir = temp_dir("pair-device-id");
        let ft = FileTransferManager::new(dir.join("file-transfer.json"), dir.join("staging"));
        let mut ctx = CompanionContext::new("AA".repeat(32));
        ctx.file_transfer = Some(ft);
        let peer_ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let peer_fp = "BB".repeat(32);

        let send = |device_id: &str| -> (u16, serde_json::Value) {
            let body = serde_json::to_vec(&serde_json::json!({
                "transport": "tls-v2",
                "deviceId": device_id,
                "deviceName": "Test Phone",
            }))
            .unwrap();
            let mut stream = MockStream::new(&body);
            let reader = BufReader::new(&mut stream);
            handle_transfer_pair_route(
                &ctx,
                reader,
                body.len(),
                true,
                peer_ip,
                Some(&peer_fp),
            )
            .unwrap();
            stream.parse_response()
        };

        // Boundary lengths: 7 rejected, 8 accepted, 128 accepted, 129 rejected.
        let id7 = "a".repeat(7);
        let id8 = "a".repeat(8);
        let id128 = "b".repeat(128);
        let id129 = "b".repeat(129);

        let (s7, j7) = send(&id7);
        assert_eq!(s7, 400, "length 7 should fail: {j7}");
        assert_eq!(j7["error"], "invalid_request");

        let (s8, j8) = send(&id8);
        assert_eq!(s8, 200, "length 8 should pass: {j8}");
        assert_eq!(j8["status"], "ready");

        let (s128, j128) = send(&id128);
        assert_eq!(s128, 200, "length 128 should pass: {j128}");
        assert_eq!(j128["status"], "ready");

        let (s129, j129) = send(&id129);
        assert_eq!(s129, 400, "length 129 should fail: {j129}");
        assert_eq!(j129["error"], "invalid_request");

        // Invalid charsets rejected.
        for bad in ["device id", "device.id", "device/id", "device:id", "设备id1234"] {
            let (status, json) = send(bad);
            assert_eq!(status, 400, "expected invalid charset for {bad:?}: {json}");
            assert_eq!(json["error"], "invalid_request");
        }

        // Valid charset (alphanumeric, '-', '_') accepted.
        let (status, json) = send("Dev_09-azAZ");
        assert_eq!(status, 200, "expected valid charset to pass: {json}");
        assert_eq!(json["status"], "ready");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn microphone_route_accepts_comma_separated_connection_upgrade() {
        let ctx = CompanionContext::new("test-fingerprint");
        ctx.microphone_active.store(true, Ordering::SeqCst);

        let mut headers = HashMap::new();
        headers.insert("upgrade".to_string(), "piulink-microphone-v1".to_string());
        headers.insert("connection".to_string(), "keep-alive, Upgrade".to_string());
        headers.insert(
            "x-piulink-session".to_string(),
            uuid::Uuid::new_v4().to_string(),
        );

        let mut stream = MockStream::new(b"");
        handle_microphone_route(&ctx, BufReader::new(&mut stream), true, &headers).unwrap();
        let (status, json) = stream.parse_response();
        assert_eq!(status, 409, "expected upgrade header check to pass and hit busy slot: {json}");
        assert_eq!(json["error"], "microphone_busy");

        // Missing upgrade token should still be rejected with 400.
        headers.insert("connection".to_string(), "keep-alive".to_string());
        let mut stream2 = MockStream::new(b"");
        handle_microphone_route(&ctx, BufReader::new(&mut stream2), true, &headers).unwrap();
        let (status2, json2) = stream2.parse_response();
        assert_eq!(status2, 400);
        assert_eq!(json2["error"], "invalid_microphone_request");
    }

    #[test]
    fn normalize_screen_point_clamps_and_handles_virtual_origin() {
        assert_eq!(normalize_screen_point(960, 540, 0, 0, 1920, 1080), Some((0.5, 0.5)));
        assert_eq!(normalize_screen_point(-960, 540, -1920, 0, 3840, 1080), Some((0.25, 0.5)));
        assert_eq!(normalize_screen_point(-50, 2000, 0, 0, 1920, 1080), Some((0.0, 1.0)));
        assert_eq!(normalize_screen_point(10, 10, 0, 0, 0, 1080), None);
    }

    #[test]
    fn ssh_routes_require_paired_tls_even_on_loopback() {
        let ctx = CompanionContext::new("test-fingerprint");
        let lo_v4 = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let mut headers = HashMap::new();
        headers.insert("host".to_string(), "127.0.0.1:48011".to_string());

        let mut stream_get = MockStream::new(b"");
        handle_ssh_route(&ctx, BufReader::new(&mut stream_get), false, lo_v4, &headers).unwrap();
        let (status_get, json_get) = stream_get.parse_response();
        assert_eq!(status_get, 403);
        assert_eq!(json_get["error"], "paired_tls_required");

        let body = br#"{"publicKey":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITest","deviceName":"attacker"}"#;
        let mut stream_post = MockStream::new(body);
        handle_ssh_authorize_route(
            &ctx,
            BufReader::new(&mut stream_post),
            body.len(),
            false,
            lo_v4,
            &headers,
        )
        .unwrap();
        let (status_post, json_post) = stream_post.parse_response();
        assert_eq!(status_post, 403);
        assert_eq!(json_post["error"], "paired_tls_required");
    }
}
