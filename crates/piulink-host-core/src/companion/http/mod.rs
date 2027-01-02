mod diagnostics;
mod display_routes;
mod redact;

#[cfg(test)]
mod tests;

pub use diagnostics::{
    build_host_diagnostics_upload_payload, collect_host_log_tail_events,
    collect_host_log_tail_events_for_config, parse_diagnostics_receipt,
    upload_diagnostics_payload, upload_diagnostics_payload_to_endpoints,
    DEFAULT_DIAGNOSTICS_ENDPOINTS,
};
pub use redact::{redact_diag_description, redact_diag_line};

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
use super::inventory::build_inventory_with_context;
use super::types::*;
use diagnostics::handle_joint_diagnostics_upload_route;
use display_routes::{handle_displays_lease_route, handle_displays_select_route};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::IpAddr;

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

pub(super) fn extract_upstream_http_status(detail: &str) -> Option<u16> {
    let marker = "failed with HTTP ";
    let rest = detail.split_once(marker)?.1;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

pub(in crate::companion) fn drain_bounded_body<R: Read>(reader: &mut R, content_length: usize) {
    // A rejected JSON request can exceed the route's own payload limit.
    // Leaving unread TLS records can reset the socket before the client sees
    // the error body. Never drain arbitrary file uploads or change admission.
    if content_length == 0 || content_length > MAX_CLIPBOARD_BODY_BYTES {
        return;
    }
    let mut remaining = content_length;
    let mut buf = [0u8; 4096];
    while remaining > 0 {
        let step = remaining.min(buf.len());
        match reader.read(&mut buf[..step]) {
            Ok(0) | Err(_) => break,
            Ok(n) => remaining -= n,
        }
    }
}

pub(in crate::companion) fn write_json_response<W: Write + ?Sized>(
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

pub(in crate::companion) fn handle_http_request<S: TerminalHttpStream>(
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
        drain_bounded_body(&mut reader, content_length);
        return write_json_response(
            reader.into_inner(),
            403,
            &serde_json::json!({"error": "paired_tls_required"}),
        );
    }

    if path.starts_with("/v1/terminal") {
        if !super::http_files::is_permanently_trusted_peer(ctx, peer_fp) {
            drain_bounded_body(&mut reader, content_length);
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "permanent_trust_required"}),
            );
        }
        let Some(handler) = &ctx.terminal_handler else {
            drain_bounded_body(&mut reader, content_length);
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
            handle_displays_select_route(ctx, reader, content_length, peer_ip, peer_fp)
        }
        ("POST", "/v1/displays/lease") => {
            handle_displays_lease_route(ctx, reader, content_length, peer_ip, peer_fp)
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
        ("POST", "/v1/ssh/authorize") => handle_ssh_authorize_route(
            ctx,
            reader,
            content_length,
            paired_tls,
            peer_fp,
            peer_ip,
            &headers,
        ),
        ("POST", "/v1/transfer/pair") => {
            handle_transfer_pair_route(ctx, reader, content_length, paired_tls, peer_ip, peer_fp)
        }
        ("GET", "/v1/transfer/roots") => {
            handle_transfer_roots_route(ctx, reader, content_length, paired_tls, peer_fp)
        }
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
            handle_joint_diagnostics_upload_route(ctx, reader, content_length, paired_tls)
        }
        _ => {
            drain_bounded_body(&mut reader, content_length);
            write_json_response(
                reader.into_inner(),
                404,
                &serde_json::json!({"error": "not_found"}),
            )
        }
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
