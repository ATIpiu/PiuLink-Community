//! Built-in zero-dependency `stdio` Model Context Protocol (MCP) Server for `piulink-linux-client mcp`
//! and `piulink-linux mcp`.
//!
//! Mirrors the Windows client MCP JSON-RPC 2.0 stdio server pattern: supports both newline-delimited
//! JSON-RPC 2.0 and `Content-Length:` framed JSON-RPC 2.0 over `stdin`/`stdout`, exposing strictly
//! read-only Linux client diagnostic and inspection tools.

use crate::cli;
use crate::{ClientPaths, DEFAULT_COMPANION_PORT};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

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

fn is_mime_header_line(line: &str) -> bool {
    let Some((name, _)) = line.split_once(':') else {
        return false;
    };
    let name = name.trim();
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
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
        if is_mime_header_line(trimmed) {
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

fn readonly_annotations() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

fn tools_catalog() -> Value {
    let ro = readonly_annotations();
    json!([
        {
            "name": "piulink_client_diagnose",
            "description": "Run diagnostics for the PiuLink Linux Client & Integrated Suite (version, display session, saved hosts, prefs validity, GTK/WebKit runtime, player/host binaries, and clipboard backend).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_client_hosts",
            "description": "List saved PiuLink Host profiles and their primary connection action (without exposing pinned certificate PEM secrets).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_client_prefs",
            "description": "Read current PiuLink Linux Client streaming preferences (resolution, FPS, bitrate, codec, HDR, audio, frame pacing).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_client_local_host_status",
            "description": "Inspect the built-in Linux Integrated Suite local Host service status.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_client_clipboard_status",
            "description": "Detect available Linux clipboard backend (Wayland/X11).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_client_probe",
            "description": "Query a remote Host's Companion TCP Marker 0x02 fingerprint.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": {
                        "type": "string",
                        "description": "Host IP address or hostname (do not pass raw invite URLs)."
                    },
                    "port": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 65535,
                        "description": "Companion TCP port (default: 48011)."
                    }
                },
                "required": ["host"],
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_client_displays",
            "description": "Query Companion Marker 0x03 display inventory from a saved and authorized Host.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": {
                        "type": "string",
                        "description": "Saved Host UUID or address."
                    },
                    "port": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 65535,
                        "description": "Companion TCP port (default: 48011)."
                    }
                },
                "required": ["host"],
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_client_apps",
            "description": "Fetch the remote application list from an authorized saved Host.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "uuid": {
                        "type": "string",
                        "description": "Saved Host UUID."
                    }
                },
                "required": ["uuid"],
                "additionalProperties": false
            },
            "annotations": ro
        },
        {
            "name": "piulink_client_discover",
            "description": "Discover online PiuLink / GameStream Hosts on the local area network (mDNS + ARP + /24 subnet scan).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "port": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 65535,
                        "description": "Target HTTP GameStream port (default: 48989)."
                    },
                    "timeoutMs": {
                        "type": "integer",
                        "minimum": 200,
                        "maximum": 10000,
                        "description": "Discovery timeout in milliseconds (default: 1500)."
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro
        }
    ])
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

fn parse_optional_port_arg(args: &Value, default_port: u16) -> Result<u16, String> {
    match args.get("port") {
        None | Some(Value::Null) => Ok(default_port),
        Some(val) => {
            let n = val
                .as_u64()
                .ok_or_else(|| "Parameter 'port' must be an integer between 1 and 65535.".to_string())?;
            if !(1..=65535).contains(&n) {
                return Err("Parameter 'port' must be between 1 and 65535.".to_string());
            }
            Ok(n as u16)
        }
    }
}

fn tool_result(payload: Value, is_error: bool) -> Value {
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
    let mut res = json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "isError": is_error
    });
    if !is_error && payload.is_object() {
        res["structuredContent"] = payload;
    }
    res
}

fn call_tool(name: &str, args: &Value, paths: &ClientPaths) -> Result<Value, (i64, String)> {
    if !args.is_object() && !args.is_null() {
        return Err((-32602, "Tool 'arguments' must be a JSON object.".into()));
    }
    match name {
        "piulink_client_diagnose" => match cli::diagnose_report_json(paths) {
            Ok(report) => Ok(tool_result(report, false)),
            Err(err) => Ok(tool_result(json!({ "error": err.to_string() }), true)),
        },
        "piulink_client_hosts" => match cli::hosts_report_json(paths) {
            Ok(report) => Ok(tool_result(report, false)),
            Err(err) => Ok(tool_result(json!({ "error": err.to_string() }), true)),
        },
        "piulink_client_prefs" => match cli::prefs_report_json(paths) {
            Ok(report) => Ok(tool_result(report, false)),
            Err(err) => Ok(tool_result(json!({ "error": err.to_string() }), true)),
        },
        "piulink_client_local_host_status" => Ok(tool_result(cli::local_host_status_json(), false)),
        "piulink_client_clipboard_status" => Ok(tool_result(cli::clipboard_status_json(), false)),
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
            let explicit_port = match args.get("port") {
                None | Some(Value::Null) => None,
                Some(_) => match parse_optional_port_arg(args, DEFAULT_COMPANION_PORT) {
                    Ok(p) => Some(p),
                    Err(msg) => return Ok(tool_result(json!({ "error": msg }), true)),
                },
            };
            match cli::probe_report_json_with_paths(Some(paths), host, explicit_port) {
                Ok(report) => Ok(tool_result(report, false)),
                Err(err) => Ok(tool_result(json!({ "error": err.to_string() }), true)),
            }
        }
        "piulink_client_displays" => {
            let Some(host) = (match parse_optional_string_arg(args, "host") {
                Ok(v) => v,
                Err(msg) => return Ok(tool_result(json!({ "error": msg }), true)),
            }) else {
                return Ok(tool_result(
                    json!({ "error": "Required parameter 'host' must be a non-empty string." }),
                    true,
                ));
            };
            let port = match parse_optional_port_arg(args, DEFAULT_COMPANION_PORT) {
                Ok(p) => p,
                Err(msg) => return Ok(tool_result(json!({ "error": msg }), true)),
            };
            match cli::displays_report_json(paths, host, port) {
                Ok(report) => Ok(tool_result(report, false)),
                Err(err) => Ok(tool_result(json!({ "error": err.to_string() }), true)),
            }
        }
        "piulink_client_apps" => {
            let Some(uuid) = (match parse_optional_string_arg(args, "uuid") {
                Ok(v) => v,
                Err(msg) => return Ok(tool_result(json!({ "error": msg }), true)),
            }) else {
                return Ok(tool_result(
                    json!({ "error": "Required parameter 'uuid' must be a non-empty string." }),
                    true,
                ));
            };
            match cli::apps_report_json(paths, uuid) {
                Ok(report) => Ok(tool_result(report, false)),
                Err(err) => Ok(tool_result(json!({ "error": err.to_string() }), true)),
            }
        }
        "piulink_client_discover" => {
            let port = match parse_optional_port_arg(args, 48989) {
                Ok(p) => p,
                Err(msg) => return Ok(tool_result(json!({ "error": msg }), true)),
            };
            let timeout_ms = match args.get("timeoutMs") {
                None | Some(Value::Null) => 1500u64,
                Some(v) => match v.as_u64() {
                    Some(ms) if (200..=10_000).contains(&ms) => ms,
                    _ => {
                        return Ok(tool_result(
                            json!({ "error": "Parameter 'timeoutMs' must be an integer between 200 and 10000." }),
                            true,
                        ))
                    }
                },
            };
            match cli::discover_report_json(paths, port, timeout_ms, false) {
                Ok(report) => Ok(tool_result(report, false)),
                Err(err) => Ok(tool_result(json!({ "error": err.to_string() }), true)),
            }
        }
        other => Err((-32602, format!("Unknown MCP tool: {other}"))),
    }
}

pub(crate) fn handle_rpc_request(req: &Value, paths: &ClientPaths) -> Option<Value> {
    let Some(obj) = req.as_object() else {
        return Some(jsonrpc_err(
            Value::Null,
            -32600,
            "Invalid Request: expected JSON object",
        ));
    };
    let id = obj.get("id").cloned();
    if matches!(id, Some(Value::Bool(_) | Value::Object(_) | Value::Array(_))) {
        return Some(jsonrpc_err(Value::Null, -32600, "Invalid Request: invalid id"));
    }
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(jsonrpc_err(
            id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request: 'jsonrpc' must be \"2.0\"",
        ));
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Some(jsonrpc_err(id.unwrap_or(Value::Null), -32600, "Invalid Request: missing 'method'"));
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
                        "name": "piulink-linux-client",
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
            match call_tool(tool_name, arguments, paths) {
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

pub(crate) fn handle_rpc_message(req: &Value, paths: &ClientPaths) -> Option<Value> {
    if let Some(batch) = req.as_array() {
        if batch.is_empty() {
            return Some(jsonrpc_err(
                Value::Null,
                -32600,
                "Invalid Request: empty batch array",
            ));
        }
        let responses: Vec<Value> = batch
            .iter()
            .filter_map(|item| handle_rpc_request(item, paths))
            .collect();
        return if responses.is_empty() {
            None
        } else {
            Some(Value::Array(responses))
        };
    }
    handle_rpc_request(req, paths)
}

pub(crate) fn serve_stream<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    paths: &ClientPaths,
) -> io::Result<()> {
    while let Some((parsed, mode)) = read_mcp_message(reader)? {
        let response = match parsed {
            Ok(val) => handle_rpc_message(&val, paths),
            Err(parse_err) => Some(jsonrpc_err(Value::Null, -32700, parse_err)),
        };
        if let Some(resp) = response {
            write_mcp_message(writer, &resp, mode)?;
        }
    }
    Ok(())
}

pub fn run_stdio_server(paths: &ClientPaths) -> anyhow::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut writer = io::BufWriter::new(stdout.lock());
    serve_stream(&mut reader, &mut writer, paths)
        .map_err(|e| anyhow::anyhow!("MCP stdio server I/O error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use uuid::Uuid;

    fn test_paths() -> ClientPaths {
        let dir = std::env::temp_dir().join(format!(
            "piulink-linux-client-mcp-test-{}",
            Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        ClientPaths::resolve(Some(dir))
    }

    #[test]
    fn newline_jsonrpc_supports_initialize_notifications_ping_tools_list_and_call() {
        let paths = test_paths();
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"piulink_client_diagnose","arguments":{}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"piulink_client_hosts","arguments":{}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"piulink_client_prefs","arguments":{}}}"#,
            "\n"
        );
        let mut reader = Cursor::new(input.as_bytes());
        let mut out = Vec::new();
        serve_stream(&mut reader, &mut out, &paths).unwrap();

        let text = String::from_utf8(out).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).expect("valid JSON line"))
            .collect();
        assert_eq!(lines.len(), 6);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[0]["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "piulink-linux-client");

        assert_eq!(lines[1]["id"], 2);
        assert_eq!(lines[1]["result"], json!({}));

        assert_eq!(lines[2]["id"], 3);
        let tools = lines[2]["result"]["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 9);
        for tool in tools {
            assert_eq!(tool["annotations"]["readOnlyHint"], json!(true));
        }

        assert_eq!(lines[3]["id"], 4);
        assert_eq!(lines[3]["result"]["isError"], false);

        assert_eq!(lines[4]["id"], 5);
        assert_eq!(lines[4]["result"]["isError"], false);

        assert_eq!(lines[5]["id"], 6);
        assert_eq!(lines[5]["result"]["isError"], false);

        let _ = std::fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn content_length_framed_jsonrpc_round_trips_and_validates_errors() {
        fn frame(v: &Value) -> Vec<u8> {
            let body = serde_json::to_vec(v).unwrap();
            let mut out = format!(
                "Content-Length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n",
                body.len()
            )
            .into_bytes();
            out.extend_from_slice(&body);
            out
        }

        let paths = test_paths();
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
        serve_stream(&mut reader, &mut out, &paths).unwrap();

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
        assert!(!responses[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("join#secret"));
        assert_eq!(responses[3]["id"], "bad-method");
        assert_eq!(responses[3]["error"]["code"], -32601);

        let _ = std::fs::remove_dir_all(&paths.data_dir);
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
        let paths = test_paths();
        let missing = handle_rpc_request(&json!({ "id": 10, "method": "ping" }), &paths)
            .expect("error response");
        assert_eq!(missing["id"], 10);
        assert_eq!(missing["error"]["code"], -32600);

        let wrong_ver = handle_rpc_request(
            &json!({ "jsonrpc": "1.0", "id": 11, "method": "ping" }),
            &paths,
        )
        .expect("error response");
        assert_eq!(wrong_ver["id"], 11);
        assert_eq!(wrong_ver["error"]["code"], -32600);

        let _ = std::fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn leading_custom_mime_headers_and_jsonrpc_batch_arrays_keep_framing_intact() {
        let paths = test_paths();
        let ping_body = br#"{"jsonrpc":"2.0","id":"x1","method":"ping"}"#;
        let batch_body = br#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","id":2,"method":"ping"}]"#;

        let mut input = Vec::new();
        input.extend_from_slice(
            format!(
                "X-Custom: 1\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: {}\r\n\r\n",
                ping_body.len()
            )
            .as_bytes(),
        );
        input.extend_from_slice(ping_body);
        input.extend_from_slice(
            format!("Accept: application/json\r\nContent-Length: {}\r\n\r\n", batch_body.len())
                .as_bytes(),
        );
        input.extend_from_slice(batch_body);

        let mut reader = Cursor::new(input);
        let mut out = Vec::new();
        serve_stream(&mut reader, &mut out, &paths).unwrap();

        // Output stream must be 100% pure Content-Length frames with ZERO raw JSONL pollution.
        assert!(
            out.starts_with(b"Content-Length: "),
            "unexpected unframed prefix: {}",
            String::from_utf8_lossy(&out)
        );
        let mut resp_reader = Cursor::new(out);
        let (first, mode1) = read_mcp_message(&mut resp_reader).unwrap().unwrap();
        assert_eq!(mode1, FramingMode::ContentLength);
        let first_val = first.unwrap();
        assert_eq!(first_val["id"], "x1");
        assert_eq!(first_val["result"], json!({}));

        let (second, mode2) = read_mcp_message(&mut resp_reader).unwrap().unwrap();
        assert_eq!(mode2, FramingMode::ContentLength);
        let second_arr = second.unwrap();
        let arr = second_arr.as_array().expect("JSON-RPC batch response array");
        assert_eq!(arr.len(), 2, "notification inside batch must not produce a response entry");
        assert_eq!(arr[0]["id"], 1);
        assert_eq!(arr[1]["id"], 2);
        assert!(read_mcp_message(&mut resp_reader).unwrap().is_none());

        // Empty batch `[]` returns -32600 Invalid Request, and notification-only batch returns None.
        let empty_resp = handle_rpc_message(&json!([]), &paths).expect("empty batch error");
        assert_eq!(empty_resp["error"]["code"], -32600);
        assert!(
            handle_rpc_message(
                &json!([{ "jsonrpc": "2.0", "method": "notifications/initialized" }]),
                &paths
            )
            .is_none()
        );

        let _ = std::fs::remove_dir_all(&paths.data_dir);
    }
}
