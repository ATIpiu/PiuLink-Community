use super::context::CompanionContext;
use super::http_aux::{
    handle_displays_clipboard_route, handle_displays_drag_out_route,
    handle_displays_microphone_route, handle_input_status_route, handle_microphone_route,
    handle_ssh_authorize_route, handle_ssh_route, handle_transfer_pair_route,
};
use super::http_display_session::handle_displays_session_route;
use super::http_files::{
    handle_transfer_download_route, handle_transfer_list_route, handle_transfer_roots_route,
    handle_transfer_upload_route,
};
use super::inventory::{build_inventory_with_context, utc_rfc3339_plus_secs};
use super::types::*;
use crate::display_topology::{
    apply_display_selection, ensure_physical_display_not_undersized,
    has_available_mttvdd_target, has_known_physical_display, validate_selection_request,
    DisplaySelectionRequest, MANAGED_VIRTUAL_DISPLAY_ID,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::IpAddr;
use std::time::{Duration, Instant};

fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> std::io::Result<String> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match reader.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => {
                if byte[0] == b'\n' {
                    break;
                }
                if byte[0] != b'\r' {
                    if buf.len() >= max_bytes {
                        return Err(std::io::Error::new(
                            ErrorKind::InvalidData,
                            "HTTP line too long",
                        ));
                    }
                    buf.push(byte[0]);
                }
            }
            Err(e) => return Err(e),
        }
    }
    String::from_utf8(buf).map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))
}

fn extract_upstream_http_status(detail: &str) -> Option<u16> {
    let marker = "failed with HTTP ";
    let rest = detail.split_once(marker)?.1;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

pub(super) fn write_json_response<W: Write>(
    writer: &mut W,
    status: u16,
    body: &serde_json::Value,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let payload = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    writer.write_all(header.as_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()
}

pub(super) fn handle_http_request<S: TerminalHttpStream>(
    stream: &mut S,
    peer_ip: IpAddr,
    peer_fp: Option<&str>,
    paired_tls: bool,
    ctx: &CompanionContext,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let request_line = read_bounded_line(&mut reader, MAX_HEADER_LINE_BYTES)?;
    if request_line.is_empty() {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let version = parts.next().unwrap_or("");
    if !(version == "HTTP/1.1" || version == "HTTP/1.0") {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "invalid_request"}),
        );
    }

    let mut headers: HashMap<String, String> = HashMap::new();
    let mut content_length_count = 0usize;
    let mut has_transfer_encoding = false;
    for _ in 0..MAX_HEADER_LINES {
        let line = read_bounded_line(&mut reader, MAX_HEADER_LINE_BYTES)?;
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "transfer-encoding" {
                has_transfer_encoding = true;
            } else if key == "content-length" {
                content_length_count += 1;
            }
            headers.insert(key, val);
        }
    }

    if has_transfer_encoding {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "transfer_encoding_unsupported"}),
        );
    }
    if content_length_count > 1 {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "duplicate_content_length"}),
        );
    }
    let content_length_u64: u64 = match headers.get("content-length") {
        None => 0,
        Some(v) => {
            let trimmed = v.trim();
            if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_content_length"}),
                );
            }
            match trimmed.parse::<u64>() {
                Ok(n) => n,
                Err(_) => {
                    return write_json_response(
                        reader.into_inner(),
                        400,
                        &serde_json::json!({"error": "invalid_content_length"}),
                    );
                }
            }
        }
    };
    let content_length: usize = content_length_u64.min(usize::MAX as u64) as usize;
    let (route_path, query) = match path.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path, None),
    };

    // /v1/displays* and /v1/terminal* require paired mTLS.
    if (path.starts_with("/v1/displays") || path.starts_with("/v1/terminal")) && !paired_tls {
        if content_length > 0 && content_length <= MAX_HTTP_BODY_BYTES {
            let mut drain = vec![0u8; content_length];
            let _ = reader.read_exact(&mut drain);
        }
        return write_json_response(
            &mut reader.into_inner(),
            403,
            &serde_json::json!({"error": "paired_tls_required"}),
        );
    }

    if path.starts_with("/v1/terminal") {
        let Some(handler) = &ctx.terminal_handler else {
            return write_json_response(
                reader.into_inner(),
                404,
                &serde_json::json!({"error": "terminal_unavailable"}),
            );
        };
        if content_length > MAX_HTTP_BODY_BYTES {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request", "message": "Request body too large."}),
            );
        }
        let mut body = vec![0u8; content_length];
        if content_length > 0 {
            reader.read_exact(&mut body)?;
        }
        let initial_stream_bytes = reader.buffer().to_vec();
        let req = TerminalHttpRequest {
            method,
            raw_target: path,
            headers: &headers,
            body,
            initial_stream_bytes,
            peer_fingerprint: peer_fp,
        };
        return handler(req, reader.into_inner());
    }

    match (method, path) {
        ("GET", "/v1/displays") => {
            let inv = build_inventory_with_context(ctx, None);
            let body = serde_json::to_value(inv).unwrap_or_default();
            write_json_response(reader.into_inner(), 200, &body)
        }
        ("POST", "/v1/displays/select") => {
            if content_length < 2 || content_length > 4096 {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            }
            let mut buf = vec![0u8; content_length];
            reader.read_exact(&mut buf)?;
            let Ok(mut req) = serde_json::from_slice::<DisplaySelectionRequest>(&buf) else {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_json"}),
                );
            };
            if let Err(err) = validate_selection_request(&req) {
                let msg = err.to_string();
                let code = if msg.contains("scale") {
                    "invalid_display_scale"
                } else if msg.contains("dimensions") || msg.contains("width and height") {
                    "invalid_resolution"
                } else {
                    "invalid_request"
                };
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": code, "detail": msg}),
                );
            }
            let exclusive = req.exclusive_display.unwrap_or(false);
            let device_id_trimmed = req
                .display_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if req.gather_windows.unwrap_or(false) && (exclusive || device_id_trimmed.is_none()) {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_window_target"}),
                );
            }
            if !exclusive
                && device_id_trimmed
                    .is_some_and(|id| id.eq_ignore_ascii_case(MANAGED_VIRTUAL_DISPLAY_ID))
                && has_known_physical_display()
            {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_display"}),
                );
            }
            if exclusive && device_id_trimmed.is_none() {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "exclusive_requires_display"}),
                );
            }
            if req.scale_percent.is_some() && device_id_trimmed.is_none() {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_display_scale"}),
                );
            }
            if !exclusive && req.width.is_some() {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_resolution"}),
                );
            }

            let request_id = req
                .request_id
                .as_deref()
                .and_then(|s| uuid::Uuid::parse_str(s).ok())
                .map(|u| u.to_string())
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            req.request_id = Some(request_id.clone());

            let mode_str = match (req.width, req.height) {
                (Some(w), Some(h)) => Some(format!("{w}x{h}x{}", req.refresh_rate.unwrap_or(60))),
                _ => None,
            };

            // Serialize the entire display selection + topology preparation / snapshot / VDD enable
            // transaction against `RecoveryWatcher::repair_desktop()` and `/v1/displays/session`.
            let _session_guard = ctx.lock_session_displays();

            let host_fp = Some(ctx.host_fingerprint.as_str());
            if let Some(fp) = peer_fp {
                let wants_managed_vdd = req.enable_virtual_display.unwrap_or(false)
                    || req
                        .display_id
                        .as_deref()
                        .is_some_and(|id| id.eq_ignore_ascii_case(MANAGED_VIRTUAL_DISPLAY_ID));
                let allow_shared = !req.exclusive_display.unwrap_or(false) && !wants_managed_vdd;
                if let Err(err) = ctx.arm_stream_launch(&request_id, fp, peer_ip) {
                    let detail = err.to_string();
                    let upstream = extract_upstream_http_status(&detail);
                    let status = if upstream == Some(409) { 409 } else { 503 };
                    let code = if status == 409 {
                        "stream_active"
                    } else {
                        "stream_launch_arm_failed"
                    };
                    if let Some(r) = ctx.recovery.as_ref() {
                        r.append_diag_line(&format!(
                            "PREPARE_ERR status={status} code={code} detail={detail}"
                        ));
                    }
                    return write_json_response(
                        reader.into_inner(),
                        status,
                        &serde_json::json!({
                            "error": code,
                            "detail": detail,
                            "upstreamStatus": upstream,
                        }),
                    );
                }
                let joined_shared = match ctx.prepare_display_lease_shared(
                    &request_id,
                    fp,
                    false,
                    None,
                    mode_str.as_deref(),
                    allow_shared,
                ) {
                    Ok(joined) => joined,
                    Err(err) => {
                        let _ = crate::stream_admin::abort_stream_prepared(
                            host_fp,
                            &request_id,
                            fp,
                        );
                        let detail = err.to_string();
                        let upstream = extract_upstream_http_status(&detail);
                        if upstream == Some(409) {
                            return write_json_response(
                                reader.into_inner(),
                                409,
                                &serde_json::json!({
                                    "error": "stream_active",
                                    "retrySamePermit": true,
                                    "detail": detail,
                                    "upstreamStatus": upstream,
                                }),
                            );
                        }
                        return write_json_response(
                            reader.into_inner(),
                            503,
                            &serde_json::json!({
                                "error": "display_lease_prepare_failed",
                                "detail": detail,
                                "upstreamStatus": upstream,
                            }),
                        );
                    }
                };
                if joined_shared {
                    if let Err(err) = ctx.prepare_display_lease_shared(
                        &request_id,
                        fp,
                        true,
                        None,
                        mode_str.as_deref(),
                        true,
                    ) {
                        let _ = crate::stream_admin::abort_stream_prepared(
                            host_fp,
                            &request_id,
                            fp,
                        );
                        let detail = err.to_string();
                        let upstream = extract_upstream_http_status(&detail);
                        let status = if upstream == Some(409) { 409 } else { 503 };
                        let code = if status == 409 {
                            "stream_active"
                        } else {
                            "display_lease_prepare_failed"
                        };
                        return write_json_response(
                            reader.into_inner(),
                            status,
                            &serde_json::json!({
                                "error": code,
                                "detail": detail,
                                "upstreamStatus": upstream,
                            }),
                        );
                    }
                    let selected_display_id = ctx
                        .selected_display_id
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone()
                        .unwrap_or_default();
                    let body = serde_json::json!({
                        "status": "ready",
                        "requestId": request_id,
                        "expiresAt": utc_rfc3339_plus_secs(45),
                        "selectedDisplayId": selected_display_id,
                        "joinedShared": true,
                    });
                    return write_json_response(reader.into_inner(), 200, &body);
                }
                if wants_managed_vdd {
                    // Snapshot clean physical display topology (primary monitor, DPI scales,
                    // modes, windows) BEFORE enabling MttVDD so PnP arrival cannot pollute
                    // the recovery baseline recorded by `apply_display_selection`.
                    // Only mark `super_screen_active = true` when the request explicitly
                    // asks for exclusive Super Screen; non-exclusive virtual display
                    // requests (extended virtual display) must keep `super_screen_active = false`.
                    let is_exclusive_request = req.exclusive_display == Some(true);
                    let snap_res = if is_exclusive_request {
                        crate::display_topology::snapshot_super_screen_recovery_if_missing(
                            ctx.recovery.as_ref(),
                            Some(false),
                        )
                    } else {
                        match crate::display_topology::snapshot_physical_recovery_if_missing_checked(
                            ctx.recovery.as_ref(),
                        ) {
                            crate::display_topology::PhysicalRecoverySnapshotOutcome::Failed(msg) => {
                                Err(anyhow::anyhow!(msg))
                            }
                            _ => Ok(()),
                        }
                    };
                    if let Err(err) = snap_res {
                        let _ = crate::stream_admin::abort_stream_prepared(host_fp, &request_id, fp);
                        return write_json_response(
                            reader.into_inner(),
                            503,
                            &serde_json::json!({
                                "error": "display_recovery_snapshot_failed",
                                "detail": err.to_string()
                            }),
                        );
                    }
                    // MttVDD reads the mode table during PnP arrival, so write any custom mode first.
                    let _ = crate::virtual_devices::ensure_vdd_curated_settings();
                    if let (Some(w), Some(h)) = (req.width, req.height) {
                        let _ = crate::virtual_devices::ensure_vdd_custom_mode(w, h, req.refresh_rate);
                    }
                    if let Err(err) = crate::stream_admin::virtual_display_enable(host_fp, &request_id, fp) {
                        if !has_available_mttvdd_target() {
                            let _ = crate::stream_admin::abort_stream_prepared(
                                host_fp,
                                &request_id,
                                fp,
                            );
                            return write_json_response(
                                reader.into_inner(),
                                503,
                                &serde_json::json!({
                                    "error": "virtual_display_enable_failed",
                                    "detail": err.to_string(),
                                }),
                            );
                        }
                    }
                    if !has_available_mttvdd_target() {
                        // Cold MttVDD enable + PnP arrival on multi-monitor GPUs can take >3s.
                        for _ in 0..100 {
                            std::thread::sleep(Duration::from_millis(100));
                            if has_available_mttvdd_target() {
                                break;
                            }
                        }
                    }
                }
            }

            match apply_display_selection(&req, ctx.recovery.as_ref()) {
                Ok(outcome) => {
                    if let (Some(w), Some(h)) = (req.width, req.height) {
                        if let Some(selected) = outcome
                            .displays
                            .iter()
                            .find(|d| d.device_id == outcome.selected_display_id)
                        {
                            let _ = ensure_physical_display_not_undersized(
                                selected,
                                w,
                                h,
                                req.refresh_rate,
                            );
                        }
                    }
                    *ctx.selected_display_id
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) =
                        Some(outcome.selected_display_id.clone());
                    *ctx.exclusive_display
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) =
                        req.exclusive_display.unwrap_or(false);
                    if req.exclusive_display.unwrap_or(false) {
                        *ctx.virtual_extension_active
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = false;
                    }

                    if let Some(fp) = peer_fp {
                        if let Err(err) = ctx.prepare_display_lease_shared(
                            &request_id,
                            fp,
                            true,
                            Some(&outcome.selected_display_id),
                            mode_str.as_deref(),
                            false,
                        ) {
                            let detail = err.to_string();
                            if device_id_trimmed.is_some() {
                                // A specific monitor was requested; roll back any exclusive
                                // topology mutation before returning a re-selectable error.
                                if req.exclusive_display.unwrap_or(false) {
                                    let _ = crate::display_topology::restore_available_physical_displays();
                                    *ctx.exclusive_display
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner()) = false;
                                }
                                let _ = crate::stream_admin::abort_stream_prepared(
                                    host_fp,
                                    &request_id,
                                    fp,
                                );
                                let upstream = extract_upstream_http_status(&detail);
                                let status = if matches!(upstream, Some(400 | 409)) {
                                    409
                                } else {
                                    503
                                };
                                let code = if status == 409 {
                                    "display_output_unavailable"
                                } else {
                                    "display_lease_prepare_failed"
                                };
                                return write_json_response(
                                    reader.into_inner(),
                                    status,
                                    &serde_json::json!({
                                        "error": code,
                                        "detail": detail,
                                        "upstreamStatus": upstream,
                                        "reselectDisplay": status == 409,
                                    }),
                                );
                            }
                            if let Err(fallback_err) = ctx.prepare_display_lease_shared(
                                &request_id,
                                fp,
                                true,
                                None,
                                mode_str.as_deref(),
                                false,
                            ) {
                                if req.exclusive_display.unwrap_or(false) {
                                    let _ = crate::display_topology::restore_available_physical_displays();
                                    *ctx.exclusive_display
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner()) = false;
                                }
                                let _ = crate::stream_admin::abort_stream_prepared(
                                    host_fp,
                                    &request_id,
                                    fp,
                                );
                                let fb_detail = fallback_err.to_string();
                                let upstream = extract_upstream_http_status(&fb_detail);
                                let status = if upstream == Some(409) { 409 } else { 503 };
                                let code = if status == 409 {
                                    "stream_active"
                                } else {
                                    "display_lease_prepare_failed"
                                };
                                return write_json_response(
                                    reader.into_inner(),
                                    status,
                                    &serde_json::json!({
                                        "error": code,
                                        "detail": fb_detail,
                                        "upstreamStatus": upstream,
                                    }),
                                );
                            }
                        }
                    }

                    let body = serde_json::json!({
                        "status": "ready",
                        "requestId": request_id,
                        "expiresAt": utc_rfc3339_plus_secs(45),
                        "selectedDisplayId": outcome.selected_display_id,
                    });
                    write_json_response(reader.into_inner(), 200, &body)
                }
                Err(err) => {
                    if req.exclusive_display.unwrap_or(false) {
                        let _ = crate::display_topology::restore_available_physical_displays();
                        *ctx.exclusive_display
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = false;
                    }
                    if let Some(fp) = peer_fp {
                        let _ =
                            crate::stream_admin::abort_stream_prepared(host_fp, &request_id, fp);
                    }
                    let detail = err.to_string();
                    let lower = detail.to_ascii_lowercase();
                    let (status_code, err_code) = if lower.contains("does not support")
                        || lower.contains("unsupported")
                    {
                        (409, "unsupported_display_mode")
                    } else if lower.contains("recovering") {
                        (409, "display_recovering")
                    } else if lower.contains("recovery") {
                        (409, "display_recovery_failed")
                    } else if lower.contains("retained") {
                        (409, "retained_application")
                    } else {
                        (503, "display_prepare_failed")
                    };
                    if let Some(r) = ctx.recovery.as_ref() {
                        r.append_diag_line(&format!(
                            "PREPARE_ERR status={status_code} code={err_code} detail={detail}"
                        ));
                    }
                    write_json_response(
                        reader.into_inner(),
                        status_code,
                        &serde_json::json!({"error": err_code, "detail": detail}),
                    )
                }
            }
        }
        ("POST", "/v1/displays/lease") => {
            if content_length < 2 || content_length > 1024 {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_lease"}),
                );
            }
            let mut buf = vec![0u8; content_length];
            reader.read_exact(&mut buf)?;
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct LeaseReq {
                request_id: String,
                action: String,
            }
            let Ok(req) = serde_json::from_slice::<LeaseReq>(&buf) else {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_lease"}),
                );
            };
            let owner = peer_fp.unwrap_or("unknown").to_string();
            let now = Instant::now();
            let ok = match req.action.as_str() {
                "acquire" | "renew" | "switch" | "keepalive" | "commit" => {
                    let reserved_expires_at = now + DISPLAY_LEASE_TTL;
                    let (acquired, prev_lease) = {
                        let mut guard = ctx.lease.lock().unwrap_or_else(|e| e.into_inner());
                        let conflict = guard
                            .as_ref()
                            .is_some_and(|l| l.expires_at > now && l.owner != owner);
                        if conflict {
                            (false, None)
                        } else {
                            let prev = guard.replace(ActiveDisplayLease {
                                owner: owner.clone(),
                                expires_at: reserved_expires_at,
                            });
                            (true, prev)
                        }
                    };
                    if !acquired {
                        false
                    } else {
                        if let Some(fp) = peer_fp {
                            if let Err(err) = ctx.arm_stream_launch(&req.request_id, fp, peer_ip) {
                                {
                                    let mut guard =
                                        ctx.lease.lock().unwrap_or_else(|e| e.into_inner());
                                    if guard.as_ref().is_some_and(|l| {
                                        l.owner == owner && l.expires_at == reserved_expires_at
                                    }) {
                                        *guard = prev_lease;
                                    }
                                }
                                let detail = err.to_string();
                                let status =
                                    extract_upstream_http_status(&detail).unwrap_or(503);
                                return write_json_response(
                                    reader.into_inner(),
                                    status,
                                    &serde_json::json!({
                                        "error": "stream_launch_arm_failed",
                                        "detail": detail,
                                    }),
                                );
                            }
                        }
                        true
                    }
                }
                "release" | "abort" => {
                    let mut guard = ctx.lease.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.as_ref().is_some_and(|l| l.owner == owner) {
                        *guard = None;
                    }
                    let has_active_lease = guard.as_ref().is_some_and(|l| l.expires_at > now);
                    drop(guard);
                    if let Some(fp) = peer_fp {
                        let _ = crate::stream_admin::abort_stream_prepared(
                            Some(&ctx.host_fingerprint),
                            &req.request_id,
                            fp,
                        );
                    }
                    // Only restore desktop when no unexpired companion lease remains AND
                    // stream admin explicitly confirms idle (never treat admin poll errors as idle).
                    // Run off the HTTP handler thread so slow SetDisplayConfig / VDD teardown
                    // never causes client lease-release timeouts or blocks the next display switch.
                    if !has_active_lease {
                        enqueue_lease_repair(ctx.clone());
                    }
                    true
                }
                _ => {
                    let _ = req.request_id;
                    return write_json_response(
                        reader.into_inner(),
                        400,
                        &serde_json::json!({"error": "invalid_lease"}),
                    );
                }
            };
            write_json_response(
                reader.into_inner(),
                if ok { 200 } else { 409 },
                &serde_json::json!({"status": if ok { "accepted" } else { "conflict" }}),
            )
        }
        ("POST", "/v1/displays/session") => {
            handle_displays_session_route(ctx, reader, content_length, peer_fp)
        }
        ("POST", "/v1/displays/input-status") => {
            handle_input_status_route(ctx, reader, content_length)
        }
        ("GET", "/v1/displays/microphone") | ("POST", "/v1/displays/microphone") => {
            handle_displays_microphone_route(ctx, method, reader, content_length)
        }
        ("GET", "/v1/displays/clipboard") | ("POST", "/v1/displays/clipboard") => {
            handle_displays_clipboard_route(ctx, method, reader, content_length)
        }
        ("POST", "/v1/displays/drag-out") => {
            handle_displays_drag_out_route(ctx, reader, content_length, paired_tls, peer_fp)
        }
        ("GET", "/v1/microphone") => handle_microphone_route(ctx, reader, paired_tls, &headers),
        ("GET", "/v1/ssh") => handle_ssh_route(ctx, reader, paired_tls, peer_ip, &headers),
        ("POST", "/v1/ssh/authorize") => {
            handle_ssh_authorize_route(
                ctx,
                reader,
                content_length,
                paired_tls,
                peer_fp,
                peer_ip,
                &headers,
            )
        }
        ("POST", "/v1/transfer/pair") => {
            handle_transfer_pair_route(ctx, reader, content_length, paired_tls, peer_ip, peer_fp)
        }
        ("GET", "/v1/transfer/roots") => handle_transfer_roots_route(ctx, reader, paired_tls),
        ("POST", "/v1/transfer/list") => {
            handle_transfer_list_route(ctx, reader, content_length, paired_tls, peer_fp)
        }
        ("POST", "/v1/transfer/download") => {
            handle_transfer_download_route(ctx, reader, &headers, content_length, paired_tls, peer_fp)
        }
        ("POST", _) if route_path == "/v1/transfer/upload" => handle_transfer_upload_route(
            ctx,
            reader,
            &headers,
            query,
            content_length_u64,
            paired_tls,
            peer_fp,
        ),
        ("POST", "/v1/diagnostics/upload") => {
            handle_joint_diagnostics_upload_route(reader, content_length, paired_tls)
        }
        _ => write_json_response(
            reader.into_inner(),
            404,
            &serde_json::json!({"error": "not_found"}),
        ),
    }
}

fn sanitize_diag_token(raw: &str, fallback: &str) -> String {
    let sanitized: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(64)
        .collect();
    if sanitized.is_empty() {
        fallback.to_string()
    } else {
        sanitized
    }
}

fn component_state_label(state: crate::models::ComponentState) -> &'static str {
    match state {
        crate::models::ComponentState::Ready => "ready",
        crate::models::ComponentState::Missing => "missing",
        crate::models::ComponentState::Stopped => "stopped",
        crate::models::ComponentState::NeedsAttention => "needs_attention",
        crate::models::ComponentState::Unknown => "unknown",
    }
}

fn gpu_vendor_label(vendor: crate::models::GpuVendor) -> &'static str {
    match vendor {
        crate::models::GpuVendor::Nvidia => "nvidia",
        crate::models::GpuVendor::Amd => "amd",
        crate::models::GpuVendor::Intel => "intel",
        crate::models::GpuVendor::Unknown => "unknown",
    }
}

pub const DEFAULT_DIAGNOSTICS_ENDPOINTS: [&str; 2] = [
    "https://piulink.atipiu.org:8443/piulink/v1/diagnostics",
    "https://atipiu.org:8443/piulink/v1/diagnostics",
];

const MAX_DIAG_LOG_TAIL_BYTES: u64 = 32 * 1024;
const MAX_DIAG_LOG_EVENTS: usize = 64;
const MAX_DIAG_LINE_CHARS: usize = 240;
const MAX_DIAG_DESCRIPTION_CHARS: usize = 500;

fn enqueue_lease_repair(ctx: CompanionContext) {
    use std::sync::{Condvar, Mutex, OnceLock};
    static REPAIR_QUEUE: OnceLock<(Mutex<Option<CompanionContext>>, Condvar)> = OnceLock::new();
    let pair = REPAIR_QUEUE.get_or_init(|| {
        let state = (Mutex::new(None::<CompanionContext>), Condvar::new());
        let _ = std::thread::Builder::new()
            .name("piulink-lease-repair".to_string())
            .spawn(|| {
                let (lock, cvar) = REPAIR_QUEUE.get().expect("initialized");
                loop {
                    let next_ctx = {
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while guard.is_none() {
                            guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                        guard.take()
                    };
                    let Some(ctx_bg) = next_ctx else { continue };
                    if ctx_bg.has_active_lease() {
                        continue;
                    }
                    let confirmed_idle =
                        matches!(ctx_bg.get_stream_state(), Ok(s) if !s.is_busy());
                    if !confirmed_idle {
                        continue;
                    }
                    if let Some(_display_guard) = ctx_bg.try_lock_session_displays() {
                        if !ctx_bg.has_active_lease() {
                            *ctx_bg
                                .selected_display_id
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) = None;
                            *ctx_bg
                                .exclusive_display
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) = false;
                            *ctx_bg
                                .virtual_extension_active
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) = false;
                            if let Some(r) = ctx_bg.recovery.as_ref() {
                                let _ = r.repair_desktop();
                            }
                        }
                    };
                }
            });
        state
    });
    let mut guard = pair.0.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(ctx);
    pair.1.notify_one();
}

fn has_diag_version_context(text: &str, start: usize) -> bool {
    let prefix = &text[..start];
    if prefix.ends_with('v') || prefix.ends_with('V') {
        let before = prefix[..prefix.len() - 1].chars().next_back();
        if before.is_none_or(|c| !c.is_ascii_alphanumeric()) {
            return true;
        }
    }
    let lower = prefix.trim_end_matches([' ', '=', ':']).to_ascii_lowercase();
    lower.ends_with("version")
        || lower.ends_with("ver")
        || lower.ends_with("build")
        || lower.ends_with("sdk")
}

fn scrub_urls(input: &str) -> String {
    const SCHEMES: [&str; 6] = [
        "https://",
        "http://",
        "piulink://",
        "rtsp://",
        "wss://",
        "ws://",
    ];
    let mut out = input.to_string();
    let mut pos = 0usize;
    while pos < out.len() {
        let lower = out[pos..].to_ascii_lowercase();
        let mut best: Option<(usize, usize)> = None;
        for scheme in SCHEMES {
            if let Some(rel) = lower.find(scheme) {
                let abs = pos + rel;
                let at_boundary = abs == 0
                    || !out[..abs]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_ascii_alphanumeric());
                if at_boundary && best.is_none_or(|(b, _)| abs < b) {
                    best = Some((abs, scheme.len()));
                }
            }
        }
        let Some((start, _)) = best else {
            break;
        };
        let rest = &out[start..];
        let len = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')'))
            .unwrap_or(rest.len());
        out.replace_range(start..start + len, "[url]");
        pos = start + "[url]".len();
    }
    out
}

fn scrub_paths(input: &str) -> String {
    let mut out = input.to_string();

    // 1. Windows user paths: <Drive>:\Users\... or <Drive>:/Users/... or Documents and Settings
    let mut pos = 0usize;
    while pos < out.len() {
        let lower = out[pos..].to_ascii_lowercase();
        let mut found: Option<usize> = None;
        for needle in [
            ":\\users\\",
            ":/users/",
            ":\\documents and settings\\",
            ":/documents and settings/",
        ] {
            if let Some(rel) = lower.find(needle) {
                let colon_idx = pos + rel;
                if colon_idx >= 1 && out.as_bytes()[colon_idx - 1].is_ascii_alphabetic() {
                    let drive_idx = colon_idx - 1;
                    let boundary_ok = drive_idx == 0
                        || !out[..drive_idx]
                            .chars()
                            .next_back()
                            .is_some_and(|c| c.is_ascii_alphanumeric());
                    if boundary_ok && found.is_none_or(|prev| drive_idx < prev) {
                        found = Some(drive_idx);
                    }
                }
            }
        }
        let Some(start) = found else {
            break;
        };
        let rest = &out[start..];
        let mut end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
            .unwrap_or(rest.len());
        // Handle spaces inside directory names (e.g. `C:\Users\John Doe\AppData\Local\ATIPiu Labs\host.log`)
        while start + end < out.len() && out.as_bytes()[start + end] == b' ' {
            let after_space = &out[start + end + 1..];
            let next_stop = after_space
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
                .unwrap_or(after_space.len());
            let token = &after_space[..next_stop];
            if token.contains('\\') || token.contains('/') {
                end += 1 + next_stop;
            } else {
                break;
            }
        }
        out.replace_range(start..start + end, "[path]");
        pos = start + "[path]".len();
    }

    // 2. Unix user paths
    for prefix in [
        "/Users/",
        "/home/",
        "/root/",
        "/data/user/",
        "/storage/emulated/",
        "/var/mobile/",
        "/private/var/",
    ] {
        let mut p = 0usize;
        while p < out.len() {
            let Some(rel) = out[p..].find(prefix) else {
                break;
            };
            let start = p + rel;
            let boundary_ok = start == 0
                || !out[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == ':');
            if !boundary_ok {
                p = start + prefix.len();
                continue;
            }
            let rest = &out[start..];
            let len = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
                .unwrap_or(rest.len());
            out.replace_range(start..start + len, "[path]");
            p = start + "[path]".len();
        }
    }

    // 3. UNC paths: \\server\share...
    let mut u = 0usize;
    while u < out.len() {
        let Some(rel) = out[u..].find("\\\\") else {
            break;
        };
        let start = u + rel;
        let rest = &out[start..];
        let len = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
            .unwrap_or(rest.len());
        if len > 2 {
            out.replace_range(start..start + len, "[path]");
            u = start + "[path]".len();
        } else {
            u = start + 2;
        }
    }

    out
}

fn scrub_secrets(input: &str) -> String {
    const SECRET_KEYS: [&str; 31] = [
        "authorization",
        "access_token",
        "refresh_token",
        "x-csrf-token",
        "private_key",
        "session_key",
        "secret_key",
        "session_id",
        "set-cookie",
        "x-meshauth",
        "credential",
        "signature",
        "password",
        "api_key",
        "session",
        "apikey",
        "bearer",
        "cookie",
        "invite",
        "passwd",
        "permit",
        "secret",
        "ticket",
        "token",
        "proof",
        "auth",
        "hmac",
        "jwt",
        "pin",
        "pwd",
        "key",
    ];
    let mut out = input.to_string();

    // 1. Bearer <token>
    let mut pos = 0usize;
    while pos < out.len() {
        let lower = out[pos..].to_ascii_lowercase();
        let Some(rel) = lower.find("bearer ") else {
            break;
        };
        let start = pos + rel;
        let boundary_ok = start == 0
            || !out[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        let val_start = start + "bearer ".len();
        if !boundary_ok {
            pos = val_start;
            continue;
        }
        let rest = &out[val_start..];
        let val_len = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ')'))
            .unwrap_or(rest.len());
        if val_len > 0 && &rest[..val_len] != "[redacted]" && &rest[..val_len] != "<redacted>" {
            out.replace_range(val_start..val_start + val_len, "[redacted]");
            pos = val_start + "[redacted]".len();
        } else {
            pos = val_start + val_len.max(1);
        }
    }

    // 2. JSON `"key": "value"` and `key=value` / `key: value`
    for key in SECRET_KEYS {
        // Avoid over-matching bare `key=` on display keys like `session_output_key`; only match `key` in JSON `"key":`
        let allow_kv = key != "key";

        // JSON pattern: `"<key>"` followed by optional spaces, `:`, optional spaces, `"..."`
        let quoted_key = format!("\"{key}\"");
        let mut p = 0usize;
        while p < out.len() {
            let lower = out[p..].to_ascii_lowercase();
            let Some(rel) = lower.find(&quoted_key) else {
                break;
            };
            let k_end = p + rel + quoted_key.len();
            let after_k = &out[k_end..];
            let ws1 = after_k.len() - after_k.trim_start_matches(' ').len();
            if after_k[ws1..].starts_with(':') {
                let after_colon = &after_k[ws1 + 1..];
                let ws2 = after_colon.len() - after_colon.trim_start_matches(' ').len();
                if after_colon[ws2..].starts_with('"') {
                    let val_start = k_end + ws1 + 1 + ws2 + 1;
                    let rest = &out[val_start..];
                    let mut val_len = 0usize;
                    let mut escaped = false;
                    for (idx, ch) in rest.char_indices() {
                        if escaped {
                            escaped = false;
                            continue;
                        }
                        if ch == '\\' {
                            escaped = true;
                            continue;
                        }
                        if ch == '"' {
                            val_len = idx;
                            break;
                        }
                        val_len = rest.len();
                    }
                    if val_len > 0
                        && &rest[..val_len] != "[redacted]"
                        && &rest[..val_len] != "<redacted>"
                    {
                        out.replace_range(val_start..val_start + val_len, "[redacted]");
                        p = val_start + "[redacted]".len() + 1;
                    } else {
                        p = val_start + val_len + 1;
                    }
                    continue;
                }
            }
            p = k_end;
        }

        if !allow_kv {
            continue;
        }

        for sep in ['=', ':'] {
            let pat = format!("{key}{sep}");
            let mut kp = 0usize;
            while kp < out.len() {
                let lower = out[kp..].to_ascii_lowercase();
                let Some(rel) = lower.find(&pat) else {
                    break;
                };
                let k_start = kp + rel;
                let boundary_ok = k_start == 0
                    || !out[..k_start]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
                let val_start = k_start + pat.len();
                if !boundary_ok {
                    kp = val_start;
                    continue;
                }
                let rest = &out[val_start..];
                let ws = if sep == ':' {
                    rest.len() - rest.trim_start_matches(' ').len()
                } else {
                    0
                };
                let actual_start = val_start + ws;
                let val_rest = &out[actual_start..];
                let val_len = val_rest
                    .find(|c: char| {
                        c.is_whitespace() || matches!(c, '&' | ';' | ',' | '"' | '\'' | ')')
                    })
                    .unwrap_or(val_rest.len());
                if val_len > 0
                    && &val_rest[..val_len] != "[redacted]"
                    && &val_rest[..val_len] != "<redacted>"
                {
                    out.replace_range(actual_start..actual_start + val_len, "[redacted]");
                    kp = actual_start + "[redacted]".len();
                } else {
                    kp = actual_start + val_len.max(1);
                }
            }
        }
    }

    out
}

fn parse_ipv4_at(bytes: &[u8], start: usize) -> Option<usize> {
    if start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'.') {
        return None;
    }
    let mut idx = start;
    for octet_i in 0..4 {
        let oct_start = idx;
        let mut val: u32 = 0;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() && idx - oct_start < 3 {
            val = val * 10 + u32::from(bytes[idx] - b'0');
            idx += 1;
        }
        if idx == oct_start || val > 255 {
            return None;
        }
        if idx < bytes.len() && bytes[idx].is_ascii_digit() {
            return None;
        }
        if octet_i < 3 {
            if idx >= bytes.len() || bytes[idx] != b'.' {
                return None;
            }
            idx += 1;
        }
    }
    if idx < bytes.len() && (bytes[idx].is_ascii_alphanumeric() || bytes[idx] == b'.') {
        return None;
    }
    // Optional `:port` suffix
    if idx + 1 < bytes.len() && bytes[idx] == b':' && bytes[idx + 1].is_ascii_digit() {
        let p_start = idx + 1;
        let mut p_end = p_start;
        while p_end < bytes.len() && bytes[p_end].is_ascii_digit() && p_end - p_start <= 5 {
            p_end += 1;
        }
        if p_end - p_start <= 5
            && (p_end == bytes.len() || !bytes[p_end].is_ascii_alphanumeric())
        {
            idx = p_end;
        }
    }
    Some(idx - start)
}

fn scrub_ips(input: &str) -> String {
    let mut out = input.to_string();
    let mut i = 0usize;
    while i < out.len() {
        let bytes = out.as_bytes();
        if bytes[i].is_ascii_digit() {
            if let Some(len) = parse_ipv4_at(bytes, i) {
                if has_diag_version_context(&out, i) {
                    i += len;
                    continue;
                }
                out.replace_range(i..i + len, "[ip]");
                i += "[ip]".len();
                continue;
            }
        }
        i += out[i..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

fn redact_diag_text_inner(raw: &str, max_chars: usize, preserve_newlines: bool) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut last_space = false;
    for ch in raw.trim().chars() {
        if preserve_newlines && matches!(ch, '\n' | '\t') {
            cleaned.push(ch);
            last_space = false;
            continue;
        }
        if ch.is_control() {
            continue;
        }
        if !preserve_newlines && ch.is_whitespace() {
            if !last_space && !cleaned.is_empty() {
                cleaned.push(' ');
                last_space = true;
            }
            continue;
        }
        cleaned.push(ch);
        last_space = false;
    }
    let s = scrub_urls(&cleaned);
    let s = scrub_secrets(&s);
    let s = scrub_paths(&s);
    let s = scrub_ips(&s);
    s.trim().chars().take(max_chars).collect::<String>().trim().to_string()
}

pub fn redact_diag_line(line: &str) -> String {
    redact_diag_text_inner(line, MAX_DIAG_LINE_CHARS, false)
}

pub fn redact_diag_description(description: &str) -> String {
    redact_diag_text_inner(description, MAX_DIAG_DESCRIPTION_CHARS, true)
}

fn read_log_tail_lines(path: &std::path::Path, max_bytes: u64) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len == 0 {
        return Vec::new();
    }
    let start = len.saturating_sub(max_bytes);
    if start > 0 && file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    lines
        .into_iter()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(redact_diag_line)
        .collect()
}

fn infer_log_level(line: &str, is_crash: bool) -> &'static str {
    if is_crash {
        return "error";
    }
    let lower = line.to_ascii_lowercase();
    if lower.contains("error") || lower.contains("panic") || lower.contains("fatal") {
        "error"
    } else if lower.contains("warn") || lower.contains("fail") || lower.contains("timeout") {
        "warning"
    } else {
        "info"
    }
}

fn push_unique_diag_candidate(
    candidates: &mut Vec<(&'static str, std::path::PathBuf, bool)>,
    label: &'static str,
    path: std::path::PathBuf,
    is_crash: bool,
) {
    if !candidates.iter().any(|(_, existing, _)| existing == &path) {
        candidates.push((label, path, is_crash));
    }
}

pub fn collect_host_log_tail_events_for_config(
    config: &crate::config::HostConfig,
    explicit_data_dir: bool,
    now_sec: u64,
) -> Vec<serde_json::Value> {
    let mut candidates: Vec<(&'static str, std::path::PathBuf, bool)> = Vec::new();
    push_unique_diag_candidate(
        &mut candidates,
        "service-crash.log",
        config.root_dir.join("service-crash.log"),
        true,
    );
    push_unique_diag_candidate(
        &mut candidates,
        "service-crash.log",
        config.root_dir.join("logs").join("service-crash.log"),
        true,
    );
    push_unique_diag_candidate(
        &mut candidates,
        "prelogin-host.log",
        config.root_dir.join("logs").join("prelogin-host.log"),
        false,
    );
    push_unique_diag_candidate(
        &mut candidates,
        "stream-host.log",
        config.root_dir.join("logs").join("stream-host.log"),
        false,
    );
    push_unique_diag_candidate(
        &mut candidates,
        "stream-host.log",
        config.root_dir.join("stream-host.log"),
        false,
    );
    push_unique_diag_candidate(
        &mut candidates,
        "host.log",
        config.root_dir.join("logs").join("host.log"),
        false,
    );
    push_unique_diag_candidate(
        &mut candidates,
        "host.log",
        config.root_dir.join("host.log"),
        false,
    );
    push_unique_diag_candidate(
        &mut candidates,
        "display-recovery.log",
        config.root_dir.join("display-recovery.log"),
        false,
    );

    if !explicit_data_dir {
        #[cfg(target_os = "windows")]
        {
            if let Some(program_data) = std::env::var_os("ProgramData") {
                let base = std::path::PathBuf::from(program_data).join("PiuLink");
                push_unique_diag_candidate(
                    &mut candidates,
                    "service-crash.log",
                    base.join("service-crash.log"),
                    true,
                );
                push_unique_diag_candidate(
                    &mut candidates,
                    "prelogin-host.log",
                    base.join("logs").join("prelogin-host.log"),
                    false,
                );
            }
            if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
                let base = std::path::PathBuf::from(local_app_data)
                    .join("ATIPiu Labs")
                    .join("PiuLink Host")
                    .join("logs");
                push_unique_diag_candidate(
                    &mut candidates,
                    "stream-host.log",
                    base.join("stream-host.log"),
                    false,
                );
                push_unique_diag_candidate(&mut candidates, "host.log", base.join("host.log"), false);
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Some(home) = std::env::var_os("HOME") {
                let base = std::path::PathBuf::from(home)
                    .join("Library")
                    .join("Logs")
                    .join("PiuLink");
                push_unique_diag_candidate(&mut candidates, "host.log", base.join("host.log"), false);
                push_unique_diag_candidate(
                    &mut candidates,
                    "stream.log",
                    base.join("stream.log"),
                    false,
                );
            }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if let Some(state_home) = std::env::var_os("XDG_STATE_HOME") {
                let base = std::path::PathBuf::from(state_home).join("piulink");
                push_unique_diag_candidate(&mut candidates, "host.log", base.join("host.log"), false);
            } else if let Some(home) = std::env::var_os("HOME") {
                let base = std::path::PathBuf::from(home)
                    .join(".local")
                    .join("state")
                    .join("piulink");
                push_unique_diag_candidate(&mut candidates, "host.log", base.join("host.log"), false);
            }
        }
    }

    let mut events = Vec::new();
    for (label, path, is_crash) in candidates {
        let lines = read_log_tail_lines(&path, MAX_DIAG_LOG_TAIL_BYTES);
        let take_n = lines.len().min(MAX_DIAG_LOG_EVENTS / 2);
        let skip_n = lines.len().saturating_sub(take_n);
        for line in lines.into_iter().skip(skip_n) {
            let detail = format!("[{label}] {line}")
                .chars()
                .take(MAX_DIAG_LINE_CHARS)
                .collect::<String>();
            events.push(serde_json::json!({
                "time": now_sec,
                "code": if is_crash { "host.crash" } else { "host.log" },
                "level": infer_log_level(&line, is_crash),
                "detail": detail,
            }));
        }
    }
    if events.len() > MAX_DIAG_LOG_EVENTS {
        let drop_n = events.len() - MAX_DIAG_LOG_EVENTS;
        events.drain(0..drop_n);
    }
    events
}

pub fn collect_host_log_tail_events(now_sec: u64) -> Vec<serde_json::Value> {
    collect_host_log_tail_events_for_config(&crate::config::HostConfig::default(), false, now_sec)
}

fn normalize_diag_version(raw: &str) -> String {
    let mut v = raw.trim();
    v = v
        .strip_prefix('v')
        .or_else(|| v.strip_prefix('V'))
        .unwrap_or(v);
    if let Some(idx) = v.find(['-', '+']) {
        if idx > 0 {
            v = &v[..idx];
        }
    }
    let parts: Vec<&str> = v.split('.').collect();
    let valid = parts.len() == 3
        && (1..=4).contains(&parts[0].len())
        && (1..=4).contains(&parts[1].len())
        && (1..=5).contains(&parts[2].len())
        && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()));
    if valid {
        v.to_string()
    } else {
        env!("CARGO_PKG_VERSION").to_string()
    }
}

pub fn build_host_diagnostics_upload_payload(
    now_sec: u64,
    host_platform: &str,
    host_version: &str,
    correlation_id: Option<&str>,
    user_description: Option<&str>,
    snapshot: &crate::models::HostSnapshot,
    extra_events: Vec<serde_json::Value>,
) -> serde_json::Value {
    let corr = correlation_id
        .map(|c| sanitize_diag_token(c, ""))
        .unwrap_or_default();
    let clean_desc = user_description
        .map(redact_diag_description)
        .unwrap_or_default();
    let description_raw = match (!corr.is_empty(), !clean_desc.is_empty()) {
        (true, true) => format!("[correlate={corr}] {clean_desc}"),
        (true, false) => format!("host-upload correlation={corr}"),
        (false, true) => clean_desc,
        (false, false) => "host-cli-upload".to_string(),
    };
    let description: String = description_raw
        .chars()
        .take(MAX_DIAG_DESCRIPTION_CHARS)
        .collect();
    let snap_detail = if corr.is_empty() {
        "host_cli_upload".to_string()
    } else {
        format!("host_cli_upload correlation={corr}")
    };
    build_diagnostics_payload_core(
        now_sec,
        host_platform,
        &normalize_diag_version(host_version),
        &description,
        &snap_detail,
        snapshot,
        extra_events,
    )
}

fn build_diagnostics_payload_core(
    now_sec: u64,
    host_platform: &str,
    version: &str,
    description: &str,
    snapshot_detail: &str,
    snapshot: &crate::models::HostSnapshot,
    extra_events: Vec<serde_json::Value>,
) -> serde_json::Value {
    let arch = sanitize_diag_token(&snapshot.architecture, "unknown");
    let engine_state = component_state_label(snapshot.sunshine.state);
    let endpoint_state = snapshot
        .sunshine_endpoint
        .as_ref()
        .map(|c| component_state_label(c.state))
        .unwrap_or("unknown");
    let display_state = snapshot
        .display
        .as_ref()
        .map(|c| component_state_label(c.state))
        .unwrap_or("unknown");
    let display_code = snapshot
        .display
        .as_ref()
        .and_then(|c| c.code.as_deref())
        .map(|code| sanitize_diag_token(code, "none"))
        .unwrap_or_else(|| "none".to_string());
    let tailscale_state = component_state_label(snapshot.tailscale.state);
    let firewall_state = snapshot
        .firewall
        .as_ref()
        .map(|c| component_state_label(c.state))
        .unwrap_or("unknown");
    let gpu_vendors: Vec<&'static str> = snapshot
        .gpus
        .iter()
        .map(|g| gpu_vendor_label(g.vendor))
        .collect();
    let gpu_vendors_str = if gpu_vendors.is_empty() {
        "none".to_string()
    } else {
        gpu_vendors.join(",")
    };
    let health_level = if snapshot.sunshine.is_ready()
        && snapshot
            .display
            .as_ref()
            .map_or(true, crate::models::ComponentHealth::is_ready)
    {
        "info"
    } else {
        "warn"
    };

    let mut events = vec![
        serde_json::json!({
            "time": now_sec,
            "code": "diag.snapshot",
            "level": "info",
            "detail": snapshot_detail,
        }),
        serde_json::json!({
            "time": now_sec,
            "code": "host.health",
            "level": health_level,
            "detail": format!(
                "arch={} engine={} endpoint={} display={} display_code={} tailscale={} firewall={} gpu_count={} gpu_vendors={} has_lan={} has_overlay={}",
                arch,
                engine_state,
                endpoint_state,
                display_state,
                display_code,
                tailscale_state,
                firewall_state,
                snapshot.gpus.len(),
                gpu_vendors_str,
                !snapshot.lan_addresses.is_empty(),
                snapshot.overlay_ready()
            ),
        }),
    ];
    events.extend(extra_events.into_iter().take(MAX_DIAG_LOG_EVENTS));

    serde_json::json!({
        "schema": 1,
        "platform": host_platform,
        "version": version,
        "description": description,
        "events": events,
    })
}

pub fn parse_diagnostics_receipt(raw_body: &str) -> anyhow::Result<String> {
    let trimmed = raw_body.trim();
    let is_valid_receipt = |s: &str| s.len() == 20 && s.bytes().all(|b| b.is_ascii_hexdigit());
    if is_valid_receipt(trimmed) {
        return Ok(trimmed.to_ascii_lowercase());
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        for key in ["receipt", "id"] {
            if let Some(candidate) = val.get(key).and_then(|v| v.as_str()).map(str::trim) {
                if is_valid_receipt(candidate) {
                    return Ok(candidate.to_ascii_lowercase());
                }
            }
        }
    }
    anyhow::bail!("Diagnostics service did not return a valid 20-character hex receipt ID")
}

pub fn upload_diagnostics_payload_to_endpoints(
    payload_json: &str,
    endpoints: &[&str],
) -> anyhow::Result<String> {
    if endpoints.is_empty() {
        anyhow::bail!("No diagnostics upload endpoints configured");
    }
    let cfg = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .http_status_as_error(false)
        .build();
    let agent = ureq::Agent::new_with_config(cfg);
    let mut last_failure: Option<String> = None;
    for endpoint in endpoints {
        match agent
            .post(*endpoint)
            .header("Content-Type", "application/json")
            .header("User-Agent", "PiuLink-Host-Diag")
            .send(payload_json)
        {
            Ok(mut resp) if resp.status().is_success() => {
                let body = resp.body_mut().read_to_string().unwrap_or_default();
                match parse_diagnostics_receipt(&body) {
                    Ok(receipt) => return Ok(receipt),
                    Err(err) => {
                        last_failure = Some(format!("{err} ({endpoint})"));
                    }
                }
            }
            Ok(mut resp) => {
                let status = resp.status();
                let detail = resp
                    .body_mut()
                    .read_to_string()
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if detail.is_empty() {
                    last_failure = Some(format!("HTTP {status} from {endpoint}"));
                } else {
                    last_failure = Some(format!("HTTP {status} from {endpoint}: {detail}"));
                }
            }
            Err(err) => {
                last_failure = Some(format!("{err} ({endpoint})"));
            }
        }
    }
    anyhow::bail!(
        "Failed to upload host diagnostics report: {}",
        last_failure.unwrap_or_else(|| "unknown error".to_string())
    )
}

pub fn upload_diagnostics_payload(payload_json: &str) -> anyhow::Result<String> {
    upload_diagnostics_payload_to_endpoints(payload_json, &DEFAULT_DIAGNOSTICS_ENDPOINTS)
}

#[cfg(test)]
fn build_joint_diagnostics_payload(
    now_sec: u64,
    host_platform: &str,
    correlation_id: &str,
    client_platform: &str,
    client_report_id: &str,
    snapshot: &crate::models::HostSnapshot,
) -> serde_json::Value {
    build_joint_diagnostics_payload_with_logs(
        now_sec,
        host_platform,
        correlation_id,
        client_platform,
        client_report_id,
        snapshot,
        Vec::new(),
    )
}

fn build_joint_diagnostics_payload_with_logs(
    now_sec: u64,
    host_platform: &str,
    correlation_id: &str,
    client_platform: &str,
    client_report_id: &str,
    snapshot: &crate::models::HostSnapshot,
    extra_events: Vec<serde_json::Value>,
) -> serde_json::Value {
    let corr = sanitize_diag_token(correlation_id, "");
    let client = sanitize_diag_token(client_platform, "unknown");
    let report = sanitize_diag_token(client_report_id, &corr);
    let snap_detail = format!(
        "joint_upload correlation={} client={} client_report={}",
        corr, client, report
    );
    let desc = format!(
        "joint-upload correlation={} client={} clientReport={}",
        corr, client, report
    );
    build_diagnostics_payload_core(
        now_sec,
        host_platform,
        env!("CARGO_PKG_VERSION"),
        &desc,
        &snap_detail,
        snapshot,
        extra_events,
    )
}

fn handle_joint_diagnostics_upload_route<S: Read + Write>(
    mut reader: BufReader<S>,
    content_length: usize,
    paired_tls: bool,
) -> std::io::Result<()> {
    if !paired_tls {
        if content_length > 0 && content_length <= MAX_HTTP_BODY_BYTES {
            let mut drain = vec![0u8; content_length];
            let _ = reader.read_exact(&mut drain);
        }
        return write_json_response(
            &mut reader.into_inner(),
            403,
            &serde_json::json!({"error": "paired_tls_required"}),
        );
    }
    let body = if content_length > 0 && content_length <= 8192 {
        let mut buf = vec![0u8; content_length];
        reader.read_exact(&mut buf)?;
        buf
    } else {
        Vec::new()
    };
    let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    let correlation_id = sanitize_diag_token(
        parsed
            .get("correlationId")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        "",
    );
    let client_platform = sanitize_diag_token(
        parsed
            .get("clientPlatform")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown"),
        "unknown",
    );
    let client_report_id = sanitize_diag_token(
        parsed
            .get("clientReportId")
            .and_then(|v| v.as_str())
            .unwrap_or(&correlation_id),
        &correlation_id,
    );

    let host_platform = if cfg!(target_os = "windows") {
        "windows-host"
    } else if cfg!(target_os = "macos") {
        "macos-host"
    } else {
        "linux-host"
    };
    let corr_bg = correlation_id.clone();
    std::thread::Builder::new()
        .name("piulink-host-joint-diag".into())
        .spawn(move || {
            let now_sec = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let snapshot = crate::diagnostics::HostDiagnosticsService::default().check();
            let log_events = collect_host_log_tail_events(now_sec);
            let payload = build_joint_diagnostics_payload_with_logs(
                now_sec,
                host_platform,
                &corr_bg,
                &client_platform,
                &client_report_id,
                &snapshot,
                log_events,
            )
            .to_string();
            let cfg = ureq::Agent::config_builder()
                .timeout_global(Some(std::time::Duration::from_secs(10)))
                .http_status_as_error(false)
                .build();
            let agent = ureq::Agent::new_with_config(cfg);
            let endpoints = [
                "https://piulink.atipiu.org:8443/piulink/v1/diagnostics",
                "https://atipiu.org:8443/piulink/v1/diagnostics",
            ];
            let mut last_failure: Option<String> = None;
            for endpoint in endpoints {
                match agent
                    .post(endpoint)
                    .header("Content-Type", "application/json")
                    .header("User-Agent", "PiuLink-Host-JointDiag")
                    .send(payload.as_str())
                {
                    Ok(resp) if resp.status().is_success() => {
                        last_failure = None;
                        break;
                    }
                    Ok(resp) => {
                        last_failure = Some(format!("HTTP {} from {endpoint}", resp.status()));
                    }
                    Err(err) => {
                        last_failure = Some(format!("{err} ({endpoint})"));
                    }
                }
            }
            if let Some(detail) = last_failure {
                eprintln!(
                    "[piulink-host] joint diagnostics upload failed for correlation={corr_bg}: {detail}"
                );
            }
        })
        .ok();

    write_json_response(
        &mut reader.into_inner(),
        200,
        &serde_json::json!({
            "ok": true,
            "accepted": true,
            "correlationId": correlation_id,
            "hostPlatform": host_platform,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ComponentHealth, ComponentState, GpuInfo, HostSnapshot};

    #[test]
    fn sanitize_diag_token_enforces_allowlist_and_length() {
        assert_eq!(sanitize_diag_token("  req_01.a-Z  ", "fb"), "req_01.a-Z");
        assert_eq!(
            sanitize_diag_token("id/1?token=secret\r\nX: y", "fb"),
            "id1tokensecretXy"
        );
        assert_eq!(sanitize_diag_token("   ///  ", "unknown"), "unknown");
        let long = "a".repeat(120);
        assert_eq!(sanitize_diag_token(&long, "fb").len(), 64);
    }

    #[test]
    fn build_joint_diagnostics_payload_sanitizes_and_omits_secrets() {
        let snapshot = HostSnapshot {
            checked_at: "2026-01-01T00:00:00Z".to_string(),
            device_name: "SECRET-USER-PC".to_string(),
            windows_version: "windows (x86_64)".to_string(),
            architecture: "x86_64".to_string(),
            gpus: vec![GpuInfo::classify("NVIDIA GeForce RTX 4090")],
            tailscale: ComponentHealth::new("Tailscale", ComponentState::Stopped, "down", None),
            sunshine: ComponentHealth::new(
                "Streaming Engine",
                ComponentState::Ready,
                "running",
                Some("Config: C:\\Users\\secret\\piulink.conf".to_string()),
            ),
            tailscale_ip: Some("100.64.1.2".to_string()),
            sunshine_endpoint: Some(ComponentHealth::new(
                "HTTP Discovery",
                ComponentState::Ready,
                "ok",
                None,
            )),
            firewall: Some(ComponentHealth::new(
                "Firewall",
                ComponentState::Ready,
                "ok",
                None,
            )),
            display: Some(
                ComponentHealth::new(
                    "Display",
                    ComponentState::NeedsAttention,
                    "no display",
                    None,
                )
                .with_code("DISPLAY_NOT_READY"),
            ),
            lan_addresses: vec!["192.168.1.55".to_string()],
        };

        let payload = build_joint_diagnostics_payload(
            1700000000,
            "windows-host",
            "corr-1\nBearer secret",
            "win/client",
            "rep 99",
            &snapshot,
        );
        let serialized = payload.to_string();

        assert!(payload["description"]
            .as_str()
            .unwrap()
            .contains("correlation=corr-1Bearersecret"));
        let events = payload["events"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1]["code"], "host.health");
        assert_eq!(events[1]["level"], "warn");
        let detail = events[1]["detail"].as_str().unwrap();
        assert!(detail.contains("engine=ready"));
        assert!(detail.contains("display=needs_attention"));
        assert!(detail.contains("display_code=DISPLAY_NOT_READY"));
        assert!(detail.contains("tailscale=stopped"));
        assert!(detail.contains("gpu_count=1"));
        assert!(detail.contains("gpu_vendors=nvidia"));
        assert!(detail.contains("has_lan=true"));
        assert!(!serialized.contains("SECRET-USER-PC"));
        assert!(!serialized.contains("192.168.1.55"));
        assert!(!serialized.contains("100.64.1.2"));
        assert!(!serialized.contains("C:\\Users\\secret"));
        assert!(!serialized.contains("RTX 4090"));
    }

    #[test]
    fn redact_diag_line_and_receipt_parser_enforce_diagnostics_contract() {
        let raw = r#"ERROR user=C:\Users\Alice\AppData\Local\ATIPiu Labs\PiuLink Host\host.log peer=192.168.1.88:48989 url=https://47.93.41.226:8443/piulink/join#secret token=mySecretTok123 version=0.7.7"#;
        let clean = redact_diag_line(raw);
        assert!(!clean.contains("Alice"), "leaked username: {clean}");
        assert!(!clean.contains("192.168.1.88"), "leaked IP: {clean}");
        assert!(!clean.contains("47.93.41.226"), "leaked URL IP: {clean}");
        assert!(!clean.contains("mySecretTok123"), "leaked token: {clean}");
        assert!(clean.contains("0.7.7"), "version should be preserved: {clean}");
        assert!(clean.chars().count() <= 240);

        assert_eq!(
            parse_diagnostics_receipt("  0123456789ABCDEF0123\n").unwrap(),
            "0123456789abcdef0123"
        );
        assert_eq!(
            parse_diagnostics_receipt(r#"{"receipt":"abcdef0123456789abcd"}"#).unwrap(),
            "abcdef0123456789abcd"
        );
        assert!(parse_diagnostics_receipt("too-short").is_err());
        assert!(parse_diagnostics_receipt("zzzzzzzzzzzzzzzzzzzz").is_err());
    }
}

impl CompanionContext {
    /// Blocking guard for `session_displays_lock`, serializing `POST /v1/displays/select`
    /// against background desktop recovery (`RecoveryWatcher::repair_desktop()`).
    pub fn lock_session_displays(&self) -> std::sync::MutexGuard<'_, ()> {
        self.session_displays_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Non-blocking guard for `session_displays_lock`, used by background recovery loops
    /// to defer repairs while an HTTP display topology operation is in flight.
    pub fn try_lock_session_displays(&self) -> Option<std::sync::MutexGuard<'_, ()>> {
        match self.session_displays_lock.try_lock() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(err)) => Some(err.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }

    pub fn is_exclusive_display(&self) -> bool {
        *self
            .exclusive_display
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_virtual_extension_active(&self) -> bool {
        *self
            .virtual_extension_active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub fn clear_stale_display_mode_flags(&self) {
        *self
            .selected_display_id
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .exclusive_display
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = false;
        *self
            .virtual_extension_active
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = false;
    }
}
