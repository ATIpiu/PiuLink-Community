//! Built-in zero-dependency `stdio` Model Context Protocol (MCP) Server for `piulink-linux-host mcp`.
//!
//! Mirrors the Windows host MCP JSON-RPC 2.0 stdio server pattern: supports both newline-delimited
//! JSON-RPC 2.0 and `Content-Length:` framed JSON-RPC 2.0 over `stdin`/`stdout`, exposing strictly
//! read-only Linux Host diagnostic and inspection tools.

use anyhow::Result;
use piulink_linux_host::host_control::HostController;
use piulink_linux_host::host_state::{HostStateStore, XdgPaths};
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, ErrorKind, Write};

const MAX_MCP_LINE_BYTES: usize = 1024 * 1024;
const MAX_MCP_HEADER_LINES: usize = 32;
const MAX_MCP_BODY_BYTES: usize = 1024 * 1024;
const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

pub struct McpContext<'a> {
    pub paths: &'a XdgPaths,
    pub store: &'a HostStateStore,
    pub sunshine: &'a HostController,
    pub companion_port: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FramingMode {
    Newline,
    ContentLength,
}

fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> io::Result<Option<String>> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match reader.read(&mut byte) {
            Ok(0) => {
                if buf.is_empty() {
                    return Ok(None);
                }
                break;
            }
            Ok(_) => {
                if byte[0] == b'\n' {
                    break;
                }
                if byte[0] != b'\r' {
                    if buf.len() >= max_bytes {
                        return Err(io::Error::new(
                            ErrorKind::InvalidData,
                            "MCP input line exceeded maximum length",
                        ));
                    }
                    buf.push(byte[0]);
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))
}

fn read_next_frame<R: BufRead>(reader: &mut R) -> io::Result<Option<(FramingMode, String)>> {
    loop {
        let Some(first_line) = read_bounded_line(reader, MAX_MCP_LINE_BYTES)? else {
            return Ok(None);
        };
        let trimmed = first_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            return Ok(Some((FramingMode::Newline, trimmed.to_string())));
        }

        let mut content_length: Option<usize> = None;
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse::<usize>().ok();
            } else if !k
                .trim()
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
            {
                return Ok(Some((FramingMode::Newline, trimmed.to_string())));
            }
        } else {
            return Ok(Some((FramingMode::Newline, trimmed.to_string())));
        }

        let mut saw_blank_line = false;
        for _ in 0..MAX_MCP_HEADER_LINES {
            let Some(hdr_line) = read_bounded_line(reader, 4096)? else {
                return Err(io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "Unexpected EOF while reading MCP headers",
                ));
            };
            let hdr_trimmed = hdr_line.trim();
            if hdr_trimmed.is_empty() {
                saw_blank_line = true;
                break;
            }
            if let Some((k, v)) = hdr_trimmed.split_once(':') {
                if k.trim().eq_ignore_ascii_case("content-length") {
                    content_length = v.trim().parse::<usize>().ok();
                }
            }
        }
        if !saw_blank_line {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "MCP frame exceeded maximum header lines without blank separator",
            ));
        }

        let Some(len) = content_length else {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "Missing or invalid Content-Length header",
            ));
        };
        if len > MAX_MCP_BODY_BYTES {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "MCP Content-Length body exceeded 1 MiB limit",
            ));
        }
        let mut body = vec![0u8; len];
        reader.read_exact(&mut body)?;
        let text =
            String::from_utf8(body).map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
        return Ok(Some((FramingMode::ContentLength, text)));
    }
}

fn write_frame<W: Write>(writer: &mut W, mode: FramingMode, message: &Value) -> io::Result<()> {
    let payload = serde_json::to_string(message)
        .map_err(|e| io::Error::new(ErrorKind::InvalidData, e.to_string()))?;
    match mode {
        FramingMode::Newline => {
            writer.write_all(payload.as_bytes())?;
            writer.write_all(b"\n")?;
        }
        FramingMode::ContentLength => {
            write!(writer, "Content-Length: {}\r\n\r\n", payload.len())?;
            writer.write_all(payload.as_bytes())?;
        }
    }
    writer.flush()
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_error(id: Value, code: i32, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
        }
    })
}

fn readonly_annotations() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

fn tool_definitions() -> Value {
    let ro = readonly_annotations();
    json!([
        {
            "name": "piulink_host_status",
            "description": "Collect Linux PiuLink Host status (version, fingerprint, session mode, ports, invite state, paired device count, displays, stream-host binary availability).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_host_doctor",
            "description": "Run Linux PiuLink Host environment diagnostics (capture/input backend, Wayland/X11, PipeWire, VA-API, ffmpeg/gstreamer, Tailscale, SSH, displays, systemd plan).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_host_displays",
            "description": "Inspect detected X11/Niri displays and Companion display inventory.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_host_port",
            "description": "Inspect active, configured, custom, and derived PiuLink Host TCP/UDP streaming and Companion ports.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_host_apps",
            "description": "List configured streaming applications on the Linux PiuLink Host.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_host_peers",
            "description": "List paired client devices on the Linux PiuLink Host (without exposing transfer token secrets).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_host_virtual_display_status",
            "description": "Inspect Linux virtual display (VKMS) availability and status.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_host_mic_status",
            "description": "Inspect PipeWire/PulseAudio virtual microphone state and planned commands.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_host_invite_status",
            "description": "Inspect invite link status and configured rendezvous service settings.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_host_unlock_plan",
            "description": "Show loginctl unlock and systemd-inhibit command plan for the active or specified session.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": {
                        "type": "string",
                        "description": "Optional loginctl session ID (defaults to auto-detected graphical session)."
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro
        }
    ])
}

fn parse_optional_string<'a>(
    args: Option<&'a Value>,
    key: &str,
) -> std::result::Result<Option<&'a str>, String> {
    let Some(val) = args.and_then(|a| a.get(key)) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let Some(s) = val.as_str() else {
        return Err(format!("Parameter '{key}' must be a string."));
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed))
    }
}

fn wrap_tool_payload(payload: Value) -> Value {
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
    let mut res = json!({
        "content": [
            {
                "type": "text",
                "text": text,
            }
        ],
        "isError": false,
    });
    if payload.is_object() {
        res["structuredContent"] = payload;
    }
    res
}

fn wrap_tool_error(msg: impl Into<String>) -> Value {
    let err_msg = msg.into();
    json!({
        "content": [
            {
                "type": "text",
                "text": serde_json::to_string_pretty(&json!({ "error": err_msg }))
                    .unwrap_or_else(|_| "{\"error\":\"tool_error\"}".to_string()),
            }
        ],
        "isError": true,
    })
}

fn dispatch_tool_call(
    name: &str,
    args: Option<&Value>,
    ctx: &McpContext<'_>,
) -> std::result::Result<Value, (i32, String)> {
    match name {
        "piulink_host_status" => Ok(wrap_tool_payload(crate::build_status_json(
            ctx.paths,
            ctx.store,
            ctx.companion_port,
        ))),
        "piulink_host_doctor" => Ok(wrap_tool_payload(crate::build_doctor_json(
            ctx.paths,
            ctx.store,
            ctx.sunshine,
            ctx.companion_port,
        ))),
        "piulink_host_displays" => Ok(wrap_tool_payload(crate::build_displays_json(ctx.paths))),
        "piulink_host_port" => Ok(wrap_tool_payload(crate::build_port_json(ctx.store))),
        "piulink_host_apps" => Ok(wrap_tool_payload(crate::build_apps_json(ctx.paths))),
        "piulink_host_peers" => Ok(wrap_tool_payload(crate::build_peers_json(ctx.store))),
        "piulink_host_virtual_display_status" => {
            Ok(wrap_tool_payload(crate::build_virtual_display_status_json()))
        }
        "piulink_host_mic_status" => match crate::build_mic_status_json(ctx.paths) {
            Ok(payload) => Ok(wrap_tool_payload(payload)),
            Err(err) => Ok(wrap_tool_error(err.to_string())),
        },
        "piulink_host_invite_status" => {
            Ok(wrap_tool_payload(crate::build_invite_status_json(ctx.store)))
        }
        "piulink_host_unlock_plan" => {
            let session = parse_optional_string(args, "session").map_err(|e| (-32602, e))?;
            match crate::build_unlock_plan_json(session) {
                Ok(payload) => Ok(wrap_tool_payload(payload)),
                Err(err) => Ok(wrap_tool_error(err.to_string())),
            }
        }
        other => Err((-32602, format!("Unknown tool '{other}'"))),
    }
}

pub fn handle_jsonrpc_message(raw: &str, ctx: &McpContext<'_>) -> Option<Value> {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(err) => return Some(jsonrpc_error(Value::Null, -32700, format!("Parse error: {err}"))),
    };
    if let Some(batch) = parsed.as_array() {
        if batch.is_empty() {
            return Some(jsonrpc_error(Value::Null, -32600, "Invalid Request: empty batch array"));
        }
        let responses: Vec<_> = batch.iter()
            .filter_map(|request| handle_jsonrpc_request(request, ctx))
            .collect();
        return (!responses.is_empty()).then_some(Value::Array(responses));
    }
    handle_jsonrpc_request(&parsed, ctx)
}

fn handle_jsonrpc_request(parsed: &Value, ctx: &McpContext<'_>) -> Option<Value> {
    let Some(obj) = parsed.as_object() else {
        return Some(jsonrpc_error(
            Value::Null,
            -32600,
            "Invalid Request: expected JSON object",
        ));
    };
    let has_id = obj.contains_key("id");
    let id = obj.get("id").cloned().unwrap_or(Value::Null);
    if !matches!(&id, Value::Null | Value::String(_) | Value::Number(_)) {
        return Some(jsonrpc_error(Value::Null, -32600, "Invalid Request: invalid id"));
    }
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(jsonrpc_error(id, -32600, "Invalid Request: jsonrpc must be '2.0'"));
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Some(jsonrpc_error(id, -32600, "Invalid Request: missing 'method'"));
    };
    let params = obj.get("params");

    // JSON-RPC 2.0 notifications (no `id` member) must never emit a response frame.
    if !has_id {
        let _ = method;
        return None;
    }

    match method {
        "initialize" => {
            let client_ver = params
                .and_then(|p| p.get("protocolVersion"))
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            let negotiated = match client_ver {
                "2024-11-05" | "2025-03-26" | "2025-06-18" => client_ver,
                _ => DEFAULT_PROTOCOL_VERSION,
            };
            Some(jsonrpc_ok(
                id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {}
                    },
                    "serverInfo": {
                        "name": "piulink-linux-host",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }),
            ))
        }
        "ping" => Some(jsonrpc_ok(id, json!({}))),
        "tools/list" => Some(jsonrpc_ok(
            id,
            json!({
                "tools": tool_definitions(),
            }),
        )),
        "tools/call" => {
            let Some(params_obj) = params.and_then(Value::as_object) else {
                return Some(jsonrpc_error(
                    id,
                    -32602,
                    "Invalid params: expected object with tool 'name'",
                ));
            };
            let Some(name) = params_obj.get("name").and_then(Value::as_str) else {
                return Some(jsonrpc_error(
                    id,
                    -32602,
                    "Invalid params: missing tool 'name'",
                ));
            };
            let args = params_obj.get("arguments");
            if let Some(a) = args {
                if !a.is_object() && !a.is_null() {
                    return Some(jsonrpc_error(
                        id,
                        -32602,
                        "Invalid params: 'arguments' must be an object",
                    ));
                }
            }
            match dispatch_tool_call(name, args, ctx) {
                Ok(result) => Some(jsonrpc_ok(id, result)),
                Err((code, msg)) => Some(jsonrpc_error(id, code, msg)),
            }
        }
        _ => Some(jsonrpc_error(
            id,
            -32601,
            format!("Method not found: {method}"),
        )),
    }
}

pub fn serve_mcp_stream<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    ctx: &McpContext<'_>,
) -> Result<()> {
    while let Some((mode, raw)) = read_next_frame(&mut reader)? {
        if let Some(response) = handle_jsonrpc_message(&raw, ctx) {
            write_frame(&mut writer, mode, &response)?;
        }
    }
    Ok(())
}

pub fn run_mcp_stdio(ctx: &McpContext<'_>) -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = stdout.lock();
    serve_mcp_stream(reader, writer, ctx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use uuid::Uuid;

    fn make_test_env() -> (std::path::PathBuf, XdgPaths, HostStateStore, HostController) {
        let dir = std::env::temp_dir().join(format!(
            "piulink-linux-host-mcp-test-{}",
            Uuid::new_v4().simple()
        ));
        let paths = XdgPaths::from_root(dir.clone());
        let store = HostStateStore::open(paths.clone()).unwrap();
        let sunshine = HostController::new(
            paths.sunshine_conf_file(),
            paths.data_dir.join("engine-auth"),
        );
        (dir, paths, store, sunshine)
    }

    #[test]
    fn mcp_batches_mix_requests_notifications_and_invalid_entries() {
        let (dir, paths, store, sunshine) = make_test_env();
        let ctx = McpContext { paths: &paths, store: &store, sunshine: &sunshine, companion_port: 48011 };
        let ping = json!({"jsonrpc":"2.0", "method":"ping", "id":7});
        let notice = json!({"jsonrpc":"2.0", "method":"notifications/initialized"});
        let raw = json!([ping, notice, 1, [], {}, {"jsonrpc":"2.0","method":"ping","id":"end"}]);
        let response = handle_jsonrpc_message(&raw.to_string(), &ctx).unwrap();
        let replies = response.as_array().unwrap();
        assert_eq!(replies.len(), 5);
        assert_eq!(replies[0]["id"], 7);
        assert!(replies[1..4].iter().all(|r| r["error"]["code"] == -32600));
        assert_eq!(replies[4]["id"], "end");
        assert!(handle_jsonrpc_message(&json!([notice]).to_string(), &ctx).is_none());
        assert_eq!(handle_jsonrpc_message("[]", &ctx).unwrap()["error"]["code"], -32600);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mcp_newline_framing_handles_initialize_notification_ping_list_and_calls() {
        let (dir, paths, store, sunshine) = make_test_env();
        let ctx = McpContext {
            paths: &paths,
            store: &store,
            sunshine: &sunshine,
            companion_port: 48011,
        };
        let input = [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"piulink_host_port","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"piulink_host_status","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"piulink_host_peers","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"unknown_tool"}}"#,
        ]
        .join("\n")
            + "\n";

        let mut out = Vec::new();
        serve_mcp_stream(Cursor::new(input.into_bytes()), &mut out, &ctx).unwrap();
        let out_str = String::from_utf8(out).unwrap();
        let responses: Vec<Value> = out_str
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();

        assert_eq!(responses.len(), 7);
        assert_eq!(responses[0]["id"], 1);
        assert_eq!(responses[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(responses[0]["result"]["serverInfo"]["name"], "piulink-linux-host");

        assert_eq!(responses[1]["id"], 2);
        assert_eq!(responses[1]["result"], json!({}));

        assert_eq!(responses[2]["id"], 3);
        let tools = responses[2]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 10);
        for tool in tools {
            assert_eq!(tool["annotations"]["readOnlyHint"], true);
        }

        assert_eq!(responses[3]["id"], 4);
        assert_eq!(responses[3]["result"]["isError"], false);

        assert_eq!(responses[4]["id"], 5);
        assert_eq!(responses[4]["result"]["isError"], false);

        assert_eq!(responses[5]["id"], 6);
        assert_eq!(responses[5]["result"]["isError"], false);

        assert_eq!(responses[6]["id"], 7);
        assert_eq!(responses[6]["error"]["code"], -32602);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_content_length_framing_roundtrips_cleanly() {
        let (dir, paths, store, sunshine) = make_test_env();
        let ctx = McpContext {
            paths: &paths,
            store: &store,
            sunshine: &sunshine,
            companion_port: 48011,
        };
        let req1 = r#"{"jsonrpc":"2.0","id":"init-1","method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#;
        let notif = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        let req2 = r#"{"jsonrpc":"2.0","id":"call-port","method":"tools/call","params":{"name":"piulink_host_port"}}"#;
        let framed = format!(
            "Content-Length: {}\r\n\r\n{}Content-Length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{}Content-Length: {}\r\n\r\n{}",
            req1.len(),
            req1,
            notif.len(),
            notif,
            req2.len(),
            req2
        );

        let mut out = Vec::new();
        serve_mcp_stream(Cursor::new(framed.into_bytes()), &mut out, &ctx).unwrap();

        let mut reader = BufReader::new(Cursor::new(out));
        let (mode1, body1) = read_next_frame(&mut reader).unwrap().unwrap();
        assert_eq!(mode1, FramingMode::ContentLength);
        let v1: Value = serde_json::from_str(&body1).unwrap();
        assert_eq!(v1["id"], "init-1");
        assert_eq!(v1["result"]["protocolVersion"], "2024-11-05");

        let (mode2, body2) = read_next_frame(&mut reader).unwrap().unwrap();
        assert_eq!(mode2, FramingMode::ContentLength);
        let v2: Value = serde_json::from_str(&body2).unwrap();
        assert_eq!(v2["id"], "call-port");
        assert_eq!(v2["result"]["isError"], false);

        assert!(read_next_frame(&mut reader).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_status_and_invite_status_redact_live_invite_secret() {
        let (dir, paths, mut store, sunshine) = make_test_env();
        store
            .set_access_password_hash(Some("deadbeef".to_string()))
            .unwrap();
        store.set_allow_public_direct(true).unwrap();
        let (raw_link, _reg) =
            piulink_linux_host::invite::InviteManager::enable(&mut store).unwrap();
        let secret_fragment = raw_link
            .split_once('#')
            .map(|(_, frag)| frag)
            .expect("invite fragment");
        assert!(!secret_fragment.is_empty());

        let ctx = McpContext {
            paths: &paths,
            store: &store,
            sunshine: &sunshine,
            companion_port: 48011,
        };
        for tool in ["piulink_host_status", "piulink_host_invite_status"] {
            let req = json!({
                "jsonrpc": "2.0",
                "id": tool,
                "method": "tools/call",
                "params": { "name": tool, "arguments": {} }
            });
            let resp = handle_jsonrpc_message(&req.to_string(), &ctx).expect("response");
            let serialized = serde_json::to_string(&resp).unwrap();
            assert!(
                !serialized.contains(secret_fragment),
                "{tool} leaked invite secret fragment"
            );
            assert!(
                !serialized.contains('#'),
                "{tool} leaked raw invite URL fragment: {serialized}"
            );
            let sc = &resp["result"]["structuredContent"];
            let invite_obj = if tool == "piulink_host_status" {
                &sc["invite"]
            } else {
                sc
            };
            assert_eq!(invite_obj["hasActiveLink"], true);
            assert_eq!(invite_obj["enabled"], true);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_rejects_excessive_headers_without_blank_separator() {
        let mut payload = String::from("Content-Length: 2\r\n");
        for i in 0..=MAX_MCP_HEADER_LINES {
            payload.push_str(&format!("X-Extra-{i}: value\r\n"));
        }
        payload.push_str("\r\n{}");
        let mut reader = BufReader::new(Cursor::new(payload.into_bytes()));
        let err = read_next_frame(&mut reader).expect_err("expected header limit error");
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    }
}
