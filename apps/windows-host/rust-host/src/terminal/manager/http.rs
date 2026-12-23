use super::{CreateSessionError, RemoteTerminalManager};
use crate::terminal::protocol::{
    is_valid_session_id, CreateTerminalSessionRequest, UPGRADE_PROTOCOL,
};
use piulink_host_core::companion::{TerminalHttpRequest, TerminalHttpStream};
use std::collections::HashMap;
use std::sync::Arc;

fn write_http_json(
    stream: &mut dyn TerminalHttpStream,
    status: u16,
    body: &serde_json::Value,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let payload = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(&payload)?;
    stream.flush()
}

fn parse_query_params(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.trim_start_matches('?').split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(k).to_ascii_lowercase(), percent_decode(v));
    }
    map
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Dispatch `/v1/terminal/*` HTTP requests from `DisplayCompanionServer`.
pub fn handle_terminal_http(
    manager: &Arc<RemoteTerminalManager>,
    req: TerminalHttpRequest<'_>,
    stream: &mut dyn TerminalHttpStream,
) -> std::io::Result<()> {
    let (path, query) = match req.raw_target.split_once('?') {
        Some((p, q)) => (p, parse_query_params(q)),
        None => (req.raw_target, HashMap::new()),
    };

    if req.method == "GET" && path == "/v1/terminal/sessions" {
        let resp = manager.get_sessions_response();
        return write_http_json(stream, 200, &serde_json::to_value(resp).unwrap_or_default());
    }

    if req.method == "POST" && path == "/v1/terminal/sessions" {
        let create_req = if req.body.is_empty() {
            CreateTerminalSessionRequest::default()
        } else {
            match serde_json::from_slice::<CreateTerminalSessionRequest>(&req.body) {
                Ok(parsed) => parsed,
                Err(_) => {
                    return write_http_json(
                        stream,
                        400,
                        &serde_json::json!({
                            "error": "invalid_json",
                            "message": "Invalid JSON request body."
                        }),
                    );
                }
            }
        };

        return match manager.create_session_for_peer(create_req, req.peer_fingerprint) {
            Ok(info) => {
                write_http_json(stream, 201, &serde_json::to_value(info).unwrap_or_default())
            }
            Err(CreateSessionError::AdminElevationDenied(msg)) => write_http_json(
                stream,
                403,
                &serde_json::json!({
                    "error": "admin_elevation_denied",
                    "message": msg
                }),
            ),
            Err(CreateSessionError::InvalidRequest(msg)) => write_http_json(
                stream,
                400,
                &serde_json::json!({
                    "error": "invalid_request",
                    "message": msg
                }),
            ),
            Err(CreateSessionError::StartFailed(msg)) => write_http_json(
                stream,
                503,
                &serde_json::json!({
                    "error": "terminal_start_failed",
                    "message": msg
                }),
            ),
        };
    }

    const SESSION_PREFIX: &str = "/v1/terminal/sessions/";
    if let Some(rest) = path.strip_prefix(SESSION_PREFIX) {
        let segments: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
        if !segments.is_empty() {
            let session_id = percent_decode(segments[0]);
            if !is_valid_session_id(&session_id) {
                return write_http_json(
                    stream,
                    400,
                    &serde_json::json!({ "error": "invalid_session_id" }),
                );
            }

            if segments.len() == 1 && req.method == "DELETE" {
                let remove_history = query
                    .get("removehistory")
                    .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");
                if !manager.delete_session(&session_id, remove_history) {
                    return write_http_json(
                        stream,
                        404,
                        &serde_json::json!({ "error": "session_not_found" }),
                    );
                }
                return write_http_json(stream, 200, &serde_json::json!({ "ok": true }));
            }

            if segments.len() == 2 && segments[1] == "transcript" && req.method == "GET" {
                let Some(transcript) = manager.get_transcript(&session_id) else {
                    return write_http_json(
                        stream,
                        404,
                        &serde_json::json!({ "error": "session_not_found" }),
                    );
                };
                return write_http_json(
                    stream,
                    200,
                    &serde_json::to_value(transcript).unwrap_or_default(),
                );
            }

            if segments.len() == 2 && segments[1] == "window" && req.method == "POST" {
                let (found, is_live, local_window_open) = manager.open_local_window(&session_id);
                if !found {
                    return write_http_json(
                        stream,
                        404,
                        &serde_json::json!({ "error": "session_not_found" }),
                    );
                }
                if !is_live {
                    return write_http_json(
                        stream,
                        409,
                        &serde_json::json!({ "error": "session_exited" }),
                    );
                }
                return write_http_json(
                    stream,
                    200,
                    &serde_json::json!({ "ok": true, "localWindowOpen": local_window_open }),
                );
            }

            if segments.len() == 2 && segments[1] == "attach" && req.method == "GET" {
                let upgrade_ok = req
                    .headers
                    .get("upgrade")
                    .is_some_and(|v| v.eq_ignore_ascii_case(UPGRADE_PROTOCOL))
                    && req
                        .headers
                        .get("connection")
                        .is_some_and(|v| v.to_ascii_lowercase().contains("upgrade"));
                if !upgrade_ok {
                    return write_http_json(
                        stream,
                        400,
                        &serde_json::json!({ "error": "invalid_terminal_upgrade" }),
                    );
                }

                if manager.get_session_info(&session_id).is_none() {
                    return write_http_json(
                        stream,
                        404,
                        &serde_json::json!({ "error": "session_not_found" }),
                    );
                }

                let cols = query.get("cols").and_then(|v| v.parse::<u16>().ok());
                let rows = query.get("rows").and_then(|v| v.parse::<u16>().ok());

                let attached = manager.attach_remote_stream_for_peer(
                    &session_id,
                    stream,
                    req.initial_stream_bytes,
                    cols,
                    rows,
                    req.peer_fingerprint,
                )?;
                if !attached {
                    return write_http_json(
                        stream,
                        404,
                        &serde_json::json!({ "error": "session_not_found" }),
                    );
                }
                return Ok(());
            }
        }
    }

    write_http_json(stream, 404, &serde_json::json!({ "error": "not_found" }))
}
