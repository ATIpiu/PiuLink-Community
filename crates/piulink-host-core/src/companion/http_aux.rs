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

        let is_mic_probe = parsed_val
            .as_ref()
            .and_then(|v| v.get("action").and_then(|a| a.as_str()))
            == Some("virtualMicrophoneUse");
        let capabilities_only = parsed_val
            .as_ref()
            .and_then(|v| v.get("capabilitiesOnly").and_then(|c| c.as_bool()))
            .unwrap_or(false);
        if let Some(val) = parsed_val {
            *ctx.last_input_status
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(val);
        }

        if is_mic_probe {
            write_json_response(
                reader.into_inner(),
                200,
                &ctx.microphone_input_status_json(capabilities_only),
            )
        } else {
            write_json_response(
                reader.into_inner(),
                200,
                &serde_json::json!({"status": "accepted"}),
            )
        }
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
                .is_some_and(|v| v.eq_ignore_ascii_case("Upgrade"))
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

pub(super) fn handle_ssh_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    reader: BufReader<&mut S>,
    paired_tls: bool,
    peer_ip: IpAddr,
) -> std::io::Result<()> {
        if !paired_tls && !canonical_peer_ip(peer_ip).is_loopback() {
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
    peer_ip: IpAddr,
) -> std::io::Result<()> {
        if !paired_tls && !canonical_peer_ip(peer_ip).is_loopback() {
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
        if req.device_id.trim().len() < 8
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
