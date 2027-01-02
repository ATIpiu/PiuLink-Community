use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};

const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";
const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
const MAX_MCP_LINE_BYTES: usize = 1024 * 1024;
const MAX_MCP_HEADER_LINE_BYTES: usize = 4096;
const MAX_MCP_HEADER_LINES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FramingMode {
    Newline,
    ContentLength,
}

fn starts_with_ignore_ascii_case(haystack: &str, prefix: &str) -> bool {
    haystack
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn looks_like_mime_header(line: &str) -> bool {
    let Some((name, _)) = line.split_once(':') else {
        return false;
    };
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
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
                            io::ErrorKind::InvalidData,
                            "MCP input line exceeded maximum length",
                        ));
                    }
                    buf.push(byte[0]);
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub(crate) fn read_mcp_message<R: BufRead>(
    reader: &mut R,
) -> io::Result<Option<(Result<Value, String>, FramingMode)>> {
    loop {
        let Some(first_line) = read_bounded_line(reader, MAX_MCP_LINE_BYTES)? else {
            return Ok(None);
        };
        let trimmed = first_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            let parsed = serde_json::from_str::<Value>(trimmed)
                .map_err(|e| format!("Invalid JSON-RPC line: {e}"));
            return Ok(Some((parsed, FramingMode::Newline)));
        }
        if looks_like_mime_header(trimmed) {
            let mut content_length: Option<usize> = None;
            if starts_with_ignore_ascii_case(trimmed, "content-length:") {
                let val = trimmed["content-length:".len()..].trim();
                let len = val.parse::<usize>().map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "Invalid Content-Length header")
                })?;
                if len > MAX_FRAME_BYTES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "MCP frame exceeds maximum allowed size",
                    ));
                }
                content_length = Some(len);
            }
            let mut saw_blank_line = false;
            for _ in 0..MAX_MCP_HEADER_LINES {
                let Some(header_line) = read_bounded_line(reader, MAX_MCP_HEADER_LINE_BYTES)?
                else {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Unexpected EOF in MCP headers",
                    ));
                };
                let h = header_line.trim();
                if h.is_empty() {
                    saw_blank_line = true;
                    break;
                }
                if starts_with_ignore_ascii_case(h, "content-length:") {
                    let val = h["content-length:".len()..].trim();
                    let len = val.parse::<usize>().map_err(|_| {
                        io::Error::new(io::ErrorKind::InvalidData, "Invalid Content-Length header")
                    })?;
                    if len > MAX_FRAME_BYTES {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "MCP frame exceeds maximum allowed size",
                        ));
                    }
                    content_length = Some(len);
                }
            }
            if !saw_blank_line {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "MCP header block exceeded maximum header count without blank separator",
                ));
            }
            let Some(len) = content_length else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Missing Content-Length header in framed MCP message",
                ));
            };
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body)?;
            let parsed = serde_json::from_slice::<Value>(&body)
                .map_err(|e| format!("Invalid JSON-RPC body: {e}"));
            return Ok(Some((parsed, FramingMode::ContentLength)));
        }
        return Ok(Some((
            Err("Unrecognized MCP framing or malformed JSON-RPC payload".to_string()),
            FramingMode::Newline,
        )));
    }
}

pub(crate) fn write_mcp_message<W: Write>(
    writer: &mut W,
    msg: &Value,
    mode: FramingMode,
) -> io::Result<()> {
    match mode {
        FramingMode::Newline => {
            let line = serde_json::to_string(msg)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            writer.write_all(line.as_bytes())?;
            writer.write_all(b"\n")?;
            writer.flush()
        }
        FramingMode::ContentLength => {
            let body = serde_json::to_vec(msg)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
            writer.write_all(&body)?;
            writer.flush()
        }
    }
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_err(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
        }
    })
}

fn tools_catalog() -> Value {
    let ro_annotations = json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
    });
    json!([
        {
            "name": "piulink_client_doctor",
            "description": "Run a stateless diagnostic health check of the PiuLink Windows Client, returning overallStatus, structured findings, HUD summary, trace state, and recent error/warning events.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "piulink_client_bundle",
            "description": "Build a sanitized offline PiuLink diagnostic bundle combining client doctor findings, recent HUD/trace telemetry, and optional local Host summary (user paths, secrets, and public IPv4 redacted).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "withLocalHost": {
                        "type": "boolean",
                        "description": "Include local piulink-host summary JSON when installed on the same machine."
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "piulink_client_qos_probe",
            "description": "Run a lightweight 24-packet STUN UDP Binding probe (8 baseline + 16 burst) to measure UDP reachability, packet loss, RTT, jitter, and suspected ISP UDP policing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Optional custom STUN server host or host:port (defaults to official STUN pool)."
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "piulink_client_hud_log",
            "description": "Read recent PiuLink client stream HUD telemetry records (resolution, codec, FPS, bitrate, RTT, encode/decode/render latency).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "lines": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Number of most recent HUD records to return (1..=200, default 20)."
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "piulink_client_trace_log",
            "description": "Read recent per-second PiuLink stream trace records from the latest active trace log file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "lines": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Number of most recent trace records to return (1..=200, default 30)."
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "piulink_client_routes",
            "description": "Inspect saved Host profiles and candidate connection routes (LAN IPv4, IPv6, Tailscale, Invite), optionally probing direct candidate TCP ports to recommend the optimal route.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": {
                        "type": "string",
                        "description": "Optional saved Host name, profile UUID, or direct host[:port] filter."
                    },
                    "probeAll": {
                        "type": "boolean",
                        "description": "Probe all non-URL direct candidate addresses (1.2s timeout) and report reachability and latency."
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "piulink_client_probe",
            "description": "Check whether a saved Host or direct host[:port] control port responds over TCP.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": {
                        "type": "string",
                        "description": "Saved Host name, profile UUID, or direct host[:port] (do not pass raw invite URLs)."
                    }
                },
                "required": ["host"],
                "additionalProperties": false
            },
            "annotations": ro_annotations
        }
    ])
}

fn parse_optional_lines_arg(args: &Value, default_lines: usize) -> Result<usize, String> {
    match args.get("lines") {
        None | Some(Value::Null) => Ok(default_lines),
        Some(val) => {
            let n = val
                .as_u64()
                .or_else(|| val.as_f64().filter(|f| f.fract() == 0.0 && *f >= 1.0).map(|f| f as u64))
                .ok_or_else(|| "Parameter 'lines' must be a positive integer.".to_string())?;
            if !(1..=200).contains(&n) {
                return Err("Parameter 'lines' must be between 1 and 200.".to_string());
            }
            Ok(n as usize)
        }
    }
}

fn parse_optional_bool_arg(args: &Value, key: &str) -> Result<Option<bool>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        _ => Err(format!("Parameter '{key}' must be a boolean.")),
    }
}

fn parse_optional_string_arg<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed))
            }
        }
        _ => Err(format!("Parameter '{key}' must be a string.")),
    }
}

fn tool_result(payload: Value, is_error: bool) -> Value {
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
    json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "isError": is_error
    })
}

fn call_tool(name: &str, args: &Value, cancel: &AtomicBool) -> Result<Value, (i64, String)> {
    if !args.is_object() && !args.is_null() {
        return Err((-32602, "Tool 'arguments' must be a JSON object.".into()));
    }
    match name {
        "piulink_client_doctor" => Ok(tool_result(crate::cli::doctor_report_json(), false)),
        "piulink_client_bundle" => {
            let with_host = match parse_optional_bool_arg(args, "withLocalHost") {
                Ok(v) => v,
                Err(msg) => return Ok(tool_result(json!({ "error": msg }), true)),
            };
            Ok(tool_result(crate::cli::build_bundle_json(with_host), false))
        }
        "piulink_client_qos_probe" => {
            let target = match parse_optional_string_arg(args, "target") {
                Ok(v) => v,
                Err(msg) => return Ok(tool_result(json!({ "error": msg }), true)),
            };
            match crate::settings::run_udp_qos_probe_report(target) {
                Ok(report) => {
                    let val = serde_json::to_value(report).unwrap_or_else(|_| json!({}));
                    Ok(tool_result(val, false))
                }
                Err(msg) => Ok(tool_result(json!({ "error": msg }), true)),
            }
        }
        "piulink_client_hud_log" => match parse_optional_lines_arg(args, 20) {
            Ok(lines) => Ok(tool_result(crate::cli::hud_log_report_json(lines), false)),
            Err(msg) => Ok(tool_result(json!({ "error": msg }), true)),
        },
        "piulink_client_trace_log" => match parse_optional_lines_arg(args, 30) {
            Ok(lines) => Ok(tool_result(crate::cli::trace_log_report_json(lines), false)),
            Err(msg) => Ok(tool_result(json!({ "error": msg }), true)),
        },
        "piulink_client_routes" => {
            let host = match parse_optional_string_arg(args, "host") {
                Ok(v) => v,
                Err(msg) => return Ok(tool_result(json!({ "error": msg }), true)),
            };
            let probe_all = match parse_optional_bool_arg(args, "probeAll") {
                Ok(v) => v.unwrap_or(false),
                Err(msg) => return Ok(tool_result(json!({ "error": msg }), true)),
            };
            match crate::cli::routes_report_json(host, probe_all, cancel) {
                Ok(report) => Ok(tool_result(report, false)),
                Err(msg) => Ok(tool_result(json!({ "error": msg }), true)),
            }
        }
        "piulink_client_probe" => {
            let Some(host) = (match parse_optional_string_arg(args, "host") {
                Ok(v) => v,
                Err(msg) => return Ok(tool_result(json!({ "error": msg }), true)),
            }) else {
                return Ok(tool_result(
                    json!({ "error": "Required parameter 'host' must be a non-empty string." }),
                    true,
                ));
            };
            match crate::cli::probe_report_json(host, cancel) {
                Ok(report) => Ok(tool_result(report, false)),
                Err(msg) => Ok(tool_result(json!({ "error": msg }), true)),
            }
        }
        other => Err((-32602, format!("Unknown MCP tool: {other}"))),
    }
}

fn handle_single_rpc_request(req: &Value, cancel: &AtomicBool) -> Option<Value> {
    let Some(obj) = req.as_object() else {
        return Some(jsonrpc_err(Value::Null, -32600, "Invalid Request: expected JSON object"));
    };
    let id = obj.get("id").cloned();
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(jsonrpc_err(
            id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request: 'jsonrpc' must be \"2.0\"",
        ));
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return id.map(|req_id| jsonrpc_err(req_id, -32600, "Invalid Request: missing 'method'"));
    };

    // JSON-RPC 2.0 notifications omit `id` and must not elicit a response.
    let Some(req_id) = id else {
        return None;
    };
    if method.starts_with("notifications/") {
        return None;
    }

    let params = obj.get("params").unwrap_or(&Value::Null);
    match method {
        "initialize" => {
            let requested_ver = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .filter(|v| v.starts_with("202"))
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            Some(jsonrpc_ok(
                req_id,
                json!({
                    "protocolVersion": requested_ver,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": {
                        "name": "piulink-client",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            ))
        }
        "ping" => Some(jsonrpc_ok(req_id, json!({}))),
        "tools/list" => Some(jsonrpc_ok(req_id, json!({ "tools": tools_catalog() }))),
        "tools/call" => {
            let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                return Some(jsonrpc_err(
                    req_id,
                    -32602,
                    "Invalid params: missing tool 'name'",
                ));
            };
            let empty_obj = json!({});
            let arguments = params.get("arguments").unwrap_or(&empty_obj);
            match call_tool(tool_name, arguments, cancel) {
                Ok(res) => Some(jsonrpc_ok(req_id, res)),
                Err((code, msg)) => Some(jsonrpc_err(req_id, code, msg)),
            }
        }
        _ => Some(jsonrpc_err(
            req_id,
            -32601,
            format!("Method not found: {method}"),
        )),
    }
}

pub(crate) fn handle_rpc_request(req: &Value, cancel: &AtomicBool) -> Option<Value> {
    if let Some(batch) = req.as_array() {
        if batch.is_empty() {
            return Some(jsonrpc_err(
                Value::Null,
                -32600,
                "Invalid Request: empty JSON-RPC batch",
            ));
        }
        let responses: Vec<Value> = batch
            .iter()
            .filter_map(|item| handle_single_rpc_request(item, cancel))
            .collect();
        return if responses.is_empty() {
            None
        } else {
            Some(Value::Array(responses))
        };
    }
    handle_single_rpc_request(req, cancel)
}

pub(crate) fn serve_stream<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    cancel: &AtomicBool,
) -> io::Result<()> {
    while !cancel.load(Ordering::Acquire) {
        let Some((parsed, mode)) = read_mcp_message(reader)? else {
            break;
        };
        let response = match parsed {
            Ok(val) => handle_rpc_request(&val, cancel),
            Err(parse_err) => Some(jsonrpc_err(Value::Null, -32700, parse_err)),
        };
        if let Some(resp) = response {
            write_mcp_message(writer, &resp, mode)?;
        }
    }
    Ok(())
}

pub(crate) fn run_stdio_server(cancel: &AtomicBool) -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut writer = io::BufWriter::new(stdout.lock());
    serve_stream(&mut reader, &mut writer, cancel)
        .map_err(|e| format!("MCP stdio server I/O error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn newline_jsonrpc_supports_initialize_notifications_ping_tools_list_and_call() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"piulink_client_doctor","arguments":{}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"piulink_client_bundle","arguments":{"withLocalHost":false}}}"#,
            "\n"
        );
        let mut reader = Cursor::new(input.as_bytes());
        let mut out = Vec::new();
        let cancel = AtomicBool::new(false);
        serve_stream(&mut reader, &mut out, &cancel).unwrap();

        let text = String::from_utf8(out).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).expect("valid JSON line"))
            .collect();
        // Notification must NOT emit a response, so 5 responses for ids 1..=5.
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[0]["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "piulink-client");

        assert_eq!(lines[1]["id"], 2);
        assert_eq!(lines[1]["result"], json!({}));

        assert_eq!(lines[2]["id"], 3);
        let tools = lines[2]["result"]["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 7);
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for expected in [
            "piulink_client_doctor",
            "piulink_client_bundle",
            "piulink_client_qos_probe",
            "piulink_client_hud_log",
            "piulink_client_trace_log",
            "piulink_client_routes",
            "piulink_client_probe",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }
        for tool in tools {
            assert_eq!(
                tool["annotations"]["readOnlyHint"],
                json!(true),
                "every MCP tool must carry readOnlyHint=true"
            );
        }

        // Doctor call must return valid JSON content containing overallStatus and findings.
        assert_eq!(lines[3]["id"], 4);
        assert_eq!(lines[3]["result"]["isError"], false);
        let doctor_payload: Value = serde_json::from_str(
            lines[3]["result"]["content"][0]["text"]
                .as_str()
                .expect("doctor text"),
        )
        .unwrap();
        assert!(matches!(
            doctor_payload["overallStatus"].as_str(),
            Some("healthy" | "degraded" | "unhealthy")
        ));
        assert!(doctor_payload["findings"].is_array());

        // Bundle call with withLocalHost=false must return valid offline bundle JSON.
        assert_eq!(lines[4]["id"], 5);
        assert_eq!(lines[4]["result"]["isError"], false);
        let bundle_payload: Value = serde_json::from_str(
            lines[4]["result"]["content"][0]["text"]
                .as_str()
                .expect("bundle text"),
        )
        .unwrap();
        assert_eq!(
            bundle_payload["kind"],
            "piulink-offline-diagnostic-bundle"
        );
        assert_eq!(bundle_payload["localHost"]["included"], false);
    }

    #[test]
    fn mcp_client_bundle_with_local_host_never_leaks_invite_token_or_ssh_username() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"piulink_client_bundle","arguments":{"withLocalHost":true}}}"#,
            "\n"
        );
        let mut reader = Cursor::new(input.as_bytes());
        let mut out = Vec::new();
        let cancel = AtomicBool::new(false);
        serve_stream(&mut reader, &mut out, &cancel).unwrap();

        let text = String::from_utf8(out).unwrap();
        let resp: Value = serde_json::from_str(text.trim()).expect("valid JSON response");
        assert_eq!(resp["id"], 1);
        assert_eq!(resp["result"]["isError"], false);
        let bundle_text = resp["result"]["content"][0]["text"]
            .as_str()
            .expect("bundle text");
        let bundle: Value = serde_json::from_str(bundle_text).expect("valid bundle JSON");
        assert_eq!(bundle["kind"], "piulink-offline-diagnostic-bundle");
        if bundle["localHost"]["collected"] == json!(true) {
            if let Some(state) = bundle["localHost"]["summary"]["state"].as_object() {
                if let Some(link) = state.get("link").and_then(|v| v.as_str()) {
                    assert!(
                        link.ends_with("#<redacted>") || !link.contains('#'),
                        "MCP bundle leaked unredacted invite link: {link}"
                    );
                }
                if let Some(ssh_user) = state.get("sshUsername").and_then(|v| v.as_str()) {
                    assert!(
                        ssh_user.is_empty() || ssh_user == "<USER>",
                        "MCP bundle leaked unredacted sshUsername: {ssh_user}"
                    );
                }
            }
        }
    }

    #[test]
    fn content_length_framed_jsonrpc_round_trips_and_validates_errors() {
        fn frame(v: &Value) -> Vec<u8> {
            let body = serde_json::to_vec(v).unwrap();
            let mut out = format!("Content-Length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n", body.len()).into_bytes();
            out.extend_from_slice(&body);
            out
        }

        let mut input = Vec::new();
        input.extend(frame(&json!({
            "jsonrpc": "2.0",
            "id": "init-1",
            "method": "initialize",
            "params": { "protocolVersion": "2025-03-26" }
        })));
        input.extend(frame(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        })));
        input.extend(frame(&json!({
            "jsonrpc": "2.0",
            "id": "call-unknown",
            "method": "tools/call",
            "params": { "name": "nonexistent_tool", "arguments": {} }
        })));
        input.extend(frame(&json!({
            "jsonrpc": "2.0",
            "id": "call-bad-probe",
            "method": "tools/call",
            "params": { "name": "piulink_client_probe", "arguments": { "host": "https://example.org/piulink/join#secret" } }
        })));
        input.extend(frame(&json!({
            "jsonrpc": "2.0",
            "id": "bad-method",
            "method": "resources/list"
        })));

        let mut reader = Cursor::new(input);
        let mut out = Vec::new();
        let cancel = AtomicBool::new(false);
        serve_stream(&mut reader, &mut out, &cancel).unwrap();

        let mut resp_reader = Cursor::new(out);
        let mut responses = Vec::new();
        while let Some((res, mode)) = read_mcp_message(&mut resp_reader).unwrap() {
            assert_eq!(mode, FramingMode::ContentLength);
            responses.push(res.unwrap());
        }
        assert_eq!(responses.len(), 4);
        assert_eq!(responses[0]["id"], "init-1");
        assert_eq!(responses[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(responses[1]["id"], "call-unknown");
        assert_eq!(responses[1]["error"]["code"], -32602);
        assert_eq!(responses[2]["id"], "call-bad-probe");
        assert_eq!(responses[2]["result"]["isError"], true);
        assert!(
            !responses[2]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("join#secret"),
            "probe error must never echo raw invite secret"
        );
        assert_eq!(responses[3]["id"], "bad-method");
        assert_eq!(responses[3]["error"]["code"], -32601);
    }

    #[test]
    fn framing_rejects_overlong_line_and_excessive_headers_without_blank_separator() {
        let overlong = vec![b'a'; MAX_MCP_LINE_BYTES + 1];
        let mut reader = Cursor::new(overlong);
        let err = read_mcp_message(&mut reader).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        let mut too_many_headers = String::from("Content-Length: 2\r\n");
        for i in 0..MAX_MCP_HEADER_LINES {
            too_many_headers.push_str(&format!("X-Extra-{i}: value\r\n"));
        }
        too_many_headers.push_str("\r\n{}");
        let mut reader = Cursor::new(too_many_headers.into_bytes());
        let err = read_mcp_message(&mut reader).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        let mut overlong_header = String::from("Content-Length: 2\r\nX-Big: ");
        overlong_header.push_str(&"x".repeat(MAX_MCP_HEADER_LINE_BYTES + 1));
        overlong_header.push_str("\r\n\r\n{}");
        let mut reader = Cursor::new(overlong_header.into_bytes());
        let err = read_mcp_message(&mut reader).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn handle_rpc_request_rejects_missing_or_invalid_jsonrpc_version() {
        let cancel = AtomicBool::new(false);

        let missing = handle_rpc_request(&json!({ "id": 1, "method": "ping" }), &cancel)
            .expect("missing jsonrpc must return Invalid Request");
        assert_eq!(missing["id"], 1);
        assert_eq!(missing["error"]["code"], -32600);

        let wrong_ver = handle_rpc_request(
            &json!({ "jsonrpc": "1.0", "id": "req-2", "method": "ping" }),
            &cancel,
        )
        .expect("wrong jsonrpc version must return Invalid Request");
        assert_eq!(wrong_ver["id"], "req-2");
        assert_eq!(wrong_ver["error"]["code"], -32600);

        let non_string_no_id =
            handle_rpc_request(&json!({ "jsonrpc": 2, "method": "ping" }), &cancel)
                .expect("non-string jsonrpc must return Invalid Request");
        assert_eq!(non_string_no_id["id"], Value::Null);
        assert_eq!(non_string_no_id["error"]["code"], -32600);
    }

    #[test]
    fn leading_custom_mime_header_preserves_content_length_framing_and_supports_jsonrpc_batches() {
        let single_body = br#"{"jsonrpc":"2.0","id":"x1","method":"ping"}"#;
        let batch_body = br#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","id":2,"method":"ping"}]"#;
        let notif_only_batch = br#"[{"jsonrpc":"2.0","method":"notifications/initialized"}]"#;
        let empty_batch = br#"[]"#;

        let mut input = Vec::new();
        input.extend_from_slice(
            format!(
                "X-Custom: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                single_body.len()
            )
            .as_bytes(),
        );
        input.extend_from_slice(single_body);

        input.extend_from_slice(
            format!(
                "X-Trace-Id: abc-123\r\nContent-Length: {}\r\n\r\n",
                batch_body.len()
            )
            .as_bytes(),
        );
        input.extend_from_slice(batch_body);

        input.extend_from_slice(
            format!("Content-Length: {}\r\n\r\n", notif_only_batch.len()).as_bytes(),
        );
        input.extend_from_slice(notif_only_batch);

        input.extend_from_slice(
            format!("Content-Length: {}\r\n\r\n", empty_batch.len()).as_bytes(),
        );
        input.extend_from_slice(empty_batch);

        let mut reader = Cursor::new(input);
        let mut out = Vec::new();
        let cancel = AtomicBool::new(false);
        serve_stream(&mut reader, &mut out, &cancel).unwrap();

        let out_str = String::from_utf8(out.clone()).unwrap();
        assert!(
            out_str.starts_with("Content-Length: "),
            "stream must never emit raw unframed JSONL before Content-Length: {out_str}"
        );

        let mut resp_reader = Cursor::new(out);
        let mut responses = Vec::new();
        while let Some((res, mode)) = read_mcp_message(&mut resp_reader).unwrap() {
            assert_eq!(mode, FramingMode::ContentLength);
            responses.push(res.unwrap());
        }
        // 3 responses: single ping, 2-element batch array (notification omitted), and empty-batch -32600 error.
        assert_eq!(responses.len(), 3);
        assert_eq!(responses[0]["id"], "x1");
        assert_eq!(responses[0]["result"], json!({}));

        let batch_resp = responses[1].as_array().expect("batch response array");
        assert_eq!(batch_resp.len(), 2);
        assert_eq!(batch_resp[0]["id"], 1);
        assert_eq!(batch_resp[0]["result"], json!({}));
        assert_eq!(batch_resp[1]["id"], 2);
        assert_eq!(batch_resp[1]["result"], json!({}));

        assert_eq!(responses[2]["id"], Value::Null);
        assert_eq!(responses[2]["error"]["code"], -32600);
    }
}
