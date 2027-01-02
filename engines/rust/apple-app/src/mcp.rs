//! Built-in zero-dependency `stdio` Model Context Protocol (MCP) Server for `piulink-mac --cli mcp`.
//!
//! Supports both standard newline-delimited JSON-RPC 2.0 and `Content-Length:` framed JSON-RPC 2.0
//! over `stdin`/`stdout`, exposing strictly read-only macOS PiuLink diagnostic tools.

use crate::cli;
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, ErrorKind, Write};

const MAX_MCP_LINE_BYTES: usize = 1024 * 1024;
const MAX_MCP_HEADER_LINES: usize = 32;
const MAX_MCP_BODY_BYTES: usize = 4 * 1024 * 1024;
const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FramingMode {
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

pub(crate) fn read_next_frame<R: BufRead>(
    reader: &mut R,
) -> io::Result<Option<(FramingMode, String)>> {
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
                "MCP header block exceeded maximum header count without blank separator",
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
                "MCP Content-Length body exceeded maximum allowed size",
            ));
        }
        let mut body = vec![0u8; len];
        reader.read_exact(&mut body)?;
        let text =
            String::from_utf8(body).map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
        return Ok(Some((FramingMode::ContentLength, text)));
    }
}

pub(crate) fn write_frame<W: Write>(
    writer: &mut W,
    mode: FramingMode,
    message: &Value,
) -> io::Result<()> {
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

fn jsonrpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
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
    json!([
        {
            "name": "piulink_mac_doctor",
            "description": "Run a stateless diagnostic health check of PiuLink on macOS, returning overallStatus, structured findings (TCC permissions, App Translocation, Host/Companion ports), derived ports, host capability status, and recent warning/error logs.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": readonly_annotations()
        },
        {
            "name": "piulink_mac_status",
            "description": "Return a concise read-only status snapshot of PiuLink on macOS (version, saved host count, Host/Companion port listening state, TCC Screen Recording and Accessibility permissions, and App Translocation status).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": readonly_annotations()
        },
        {
            "name": "piulink_mac_port",
            "description": "Inspect the configured base HTTP port and all derived PiuLink TCP/UDP streaming, RTSP, Companion mTLS, and file transfer ports on macOS.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": readonly_annotations()
        },
        {
            "name": "piulink_mac_logs",
            "description": "Read sanitized recent PiuLink macOS log entries (host.log, player.log, app.log) with optional line limit and severity filter (user paths and secrets redacted).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "lines": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 300,
                        "description": "Maximum number of tail lines per log file to inspect (1..=300, default 50)."
                    },
                    "level": {
                        "type": "string",
                        "enum": ["all", "warn", "error"],
                        "description": "Minimum severity filter (default: all)."
                    }
                },
                "additionalProperties": false
            },
            "annotations": readonly_annotations()
        },
        {
            "name": "piulink_mac_probe",
            "description": "Check whether a target host[:port] control port responds over TCP and measure connection latency.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host": {
                        "type": "string",
                        "description": "Target host or host[:port] (do not pass raw invite URLs)."
                    }
                },
                "required": ["host"],
                "additionalProperties": false
            },
            "annotations": readonly_annotations()
        },
        {
            "name": "piulink_mac_skill_status",
            "description": "Check whether the embedded piulink-diagnose AI skill is installed and up to date across local AI agent skill directories.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": readonly_annotations()
        }
    ])
}

fn parse_optional_lines(args: &Value, default_lines: usize, max_lines: usize) -> Result<usize, String> {
    match args.get("lines") {
        None | Some(Value::Null) => Ok(default_lines),
        Some(val) => {
            let n = val
                .as_u64()
                .or_else(|| {
                    val.as_f64()
                        .filter(|f| f.fract() == 0.0 && *f >= 1.0)
                        .map(|f| f as u64)
                })
                .ok_or_else(|| "Parameter 'lines' must be a positive integer.".to_string())?;
            if !(1..=(max_lines as u64)).contains(&n) {
                return Err(format!("Parameter 'lines' must be between 1 and {max_lines}."));
            }
            Ok(n as usize)
        }
    }
}

fn parse_optional_string<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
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

fn wrap_tool_payload(payload: Value, is_error: bool) -> Value {
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
    let mut res = json!({
        "content": [
            {
                "type": "text",
                "text": text,
            }
        ],
        "isError": is_error,
    });
    if !is_error && payload.is_object() {
        res["structuredContent"] = payload;
    }
    res
}

fn wrap_tool_error(msg: impl Into<String>) -> Value {
    wrap_tool_payload(json!({ "error": msg.into() }), true)
}

fn call_tool(name: &str, args: &Value) -> Result<Value, (i64, String)> {
    if !args.is_object() && !args.is_null() {
        return Err((-32602, "Tool 'arguments' must be a JSON object.".into()));
    }
    match name {
        "piulink_mac_doctor" => {
            let (_, payload) = cli::build_doctor_json();
            Ok(wrap_tool_payload(payload, false))
        }
        "piulink_mac_status" => Ok(wrap_tool_payload(cli::build_status_json(), false)),
        "piulink_mac_port" => Ok(wrap_tool_payload(cli::build_port_json(), false)),
        "piulink_mac_logs" => {
            let lines = match parse_optional_lines(args, 50, 300) {
                Ok(v) => v,
                Err(msg) => return Ok(wrap_tool_error(msg)),
            };
            let level = match parse_optional_string(args, "level") {
                Ok(Some(s)) => s.to_ascii_lowercase(),
                Ok(None) => "all".to_string(),
                Err(msg) => return Ok(wrap_tool_error(msg)),
            };
            if !matches!(level.as_str(), "all" | "warn" | "warning" | "error") {
                return Ok(wrap_tool_error(
                    "Invalid 'level': expected 'all', 'warn', or 'error'.",
                ));
            }
            Ok(wrap_tool_payload(
                cli::build_logs_json(None, lines, &level),
                false,
            ))
        }
        "piulink_mac_probe" => {
            let Some(host) = (match parse_optional_string(args, "host") {
                Ok(v) => v,
                Err(msg) => return Ok(wrap_tool_error(msg)),
            }) else {
                return Ok(wrap_tool_error(
                    "Required parameter 'host' must be a non-empty string.",
                ));
            };
            match cli::probe_target_json(host) {
                Ok((_, payload)) => Ok(wrap_tool_payload(payload, false)),
                Err(msg) => Ok(wrap_tool_error(msg)),
            }
        }
        "piulink_mac_skill_status" => match cli::build_skill_status_json(true) {
            Ok(payload) => Ok(wrap_tool_payload(payload, false)),
            Err(msg) => Ok(wrap_tool_error(msg)),
        },
        other => Err((-32602, format!("Unknown MCP tool: {other}"))),
    }
}

pub(crate) fn handle_jsonrpc_message(raw: &str) -> Option<Value> {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(err) => {
            return Some(jsonrpc_error(
                Value::Null,
                -32700,
                format!("Parse error: {err}"),
            ))
        }
    };
    if let Some(batch) = parsed.as_array() {
        if batch.is_empty() {
            return Some(jsonrpc_error(Value::Null, -32600, "Invalid Request: empty batch"));
        }
        let replies: Vec<Value> = batch.iter().filter_map(handle_jsonrpc_item).collect();
        return (!replies.is_empty()).then_some(Value::Array(replies));
    }
    handle_jsonrpc_item(&parsed)
}

// Only the top-level value may be a batch. A nested array is one invalid item.
fn handle_jsonrpc_item(parsed: &Value) -> Option<Value> {
    let Some(obj) = parsed.as_object() else {
        return Some(jsonrpc_error(
            Value::Null,
            -32600,
            "Invalid Request: expected JSON object",
        ));
    };
    let has_id = obj.contains_key("id");
    let id = obj.get("id").cloned().unwrap_or(Value::Null);
    if !matches!(id, Value::Null | Value::Number(_) | Value::String(_)) {
        return Some(jsonrpc_error(Value::Null, -32600, "Invalid Request: invalid id"));
    }
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(jsonrpc_error(id, -32600, "Invalid Request: jsonrpc must be '2.0'"));
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Some(jsonrpc_error(id, -32600, "Invalid Request: missing 'method'"));
    };

    // JSON-RPC 2.0 notifications omit `id` and must not elicit a response.
    if !has_id {
        return None;
    }

    let params = obj.get("params").unwrap_or(&Value::Null);
    match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            let negotiated = match requested {
                "2024-11-05" | "2025-03-26" | "2025-06-18" => requested,
                _ => DEFAULT_PROTOCOL_VERSION,
            };
            Some(jsonrpc_ok(
                id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": {
                        "name": "piulink-mac",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }),
            ))
        }
        "ping" => Some(jsonrpc_ok(id, json!({}))),
        "tools/list" => Some(jsonrpc_ok(id, json!({ "tools": tools_catalog() }))),
        "tools/call" => {
            let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                return Some(jsonrpc_error(
                    id,
                    -32602,
                    "Invalid params: missing tool 'name'",
                ));
            };
            let empty_obj = json!({});
            let arguments = params.get("arguments").unwrap_or(&empty_obj);
            match call_tool(tool_name, arguments) {
                Ok(res) => Some(jsonrpc_ok(id, res)),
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

pub(crate) fn serve_stream<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
) -> io::Result<()> {
    while let Some((mode, raw)) = read_next_frame(&mut reader)? {
        if let Some(response) = handle_jsonrpc_message(&raw) {
            write_frame(&mut writer, mode, &response)?;
        }
    }
    Ok(())
}

pub fn run_mcp_stdio() -> Result<u8, String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = io::BufWriter::new(stdout.lock());
    serve_stream(reader, writer).map_err(|e| format!("MCP stdio server I/O error: {e}"))?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn batch_preserves_framing_and_omits_notifications() {
        for mode in [FramingMode::Newline, FramingMode::ContentLength] {
            let mut input = Vec::new();
            let notice = json!({"jsonrpc":"2.0", "method":"notifications/initialized"});
            let ping = json!({"jsonrpc":"2.0", "method":"ping", "id":"测试"});
            write_frame(&mut input, mode, &json!([notice])).unwrap();
            write_frame(&mut input, mode, &json!([notice, ping, null, {}, [ping]])).unwrap();
            write_frame(&mut input, mode, &json!([])).unwrap();
            let mut output = Vec::new();
            serve_stream(Cursor::new(input), &mut output).unwrap();
            let mut replies = Cursor::new(output);
            let (actual, mixed) = read_next_frame(&mut replies).unwrap().unwrap();
            assert_eq!(mode, actual);
            let parsed: Value = serde_json::from_str(&mixed).unwrap();
            assert_eq!(parsed.as_array().unwrap().len(), 4);
            assert_eq!(parsed[0]["id"], "测试");
            assert_eq!(parsed[0]["result"], json!({}));
            for i in 1..4 {
                assert_eq!(parsed[i]["error"]["code"], -32600);
                assert_eq!(parsed[i]["id"], Value::Null);
            }
            let (_, empty) = read_next_frame(&mut replies).unwrap().unwrap();
            assert_eq!(serde_json::from_str::<Value>(&empty).unwrap()["error"]["code"], -32600);
            assert!(read_next_frame(&mut replies).unwrap().is_none());
        }
    }

    #[test]
    fn newline_framing_handles_initialize_notification_ping_list_and_calls() {
        let input = [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"piulink_mac_doctor","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"piulink_mac_status","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"piulink_mac_port","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"piulink_mac_logs","arguments":{"lines":10,"level":"warn"}}}"#,
            r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"unknown_tool","arguments":{}}}"#,
        ]
        .join("\n")
            + "\n";

        let mut out = Vec::new();
        serve_stream(Cursor::new(input.into_bytes()), &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let responses: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).expect("valid JSON line"))
            .collect();

        // Notification must NOT emit a response: 9 inputs -> 8 responses.
        assert_eq!(responses.len(), 8);
        assert_eq!(responses[0]["id"], 1);
        assert_eq!(responses[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(responses[0]["result"]["serverInfo"]["name"], "piulink-mac");

        assert_eq!(responses[1]["id"], 2);
        assert_eq!(responses[1]["result"], json!({}));

        assert_eq!(responses[2]["id"], 3);
        let tools = responses[2]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 6);
        let expected_names = [
            "piulink_mac_doctor",
            "piulink_mac_status",
            "piulink_mac_port",
            "piulink_mac_logs",
            "piulink_mac_probe",
            "piulink_mac_skill_status",
        ];
        for (tool, expected) in tools.iter().zip(expected_names.iter()) {
            assert_eq!(tool["name"], *expected);
            assert_eq!(tool["annotations"]["readOnlyHint"], true);
        }

        assert_eq!(responses[3]["id"], 4);
        assert_eq!(responses[3]["result"]["isError"], false);
        let doctor: Value =
            serde_json::from_str(responses[3]["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert!(matches!(
            doctor["overallStatus"].as_str(),
            Some("healthy" | "degraded" | "unhealthy")
        ));

        assert_eq!(responses[4]["id"], 5);
        assert_eq!(responses[4]["result"]["isError"], false);

        assert_eq!(responses[5]["id"], 6);
        assert_eq!(responses[5]["result"]["isError"], false);
        let port: Value =
            serde_json::from_str(responses[5]["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(port["http"], 48989);
        assert_eq!(port["companion"], 48011);

        assert_eq!(responses[6]["id"], 7);
        assert_eq!(responses[6]["result"]["isError"], false);

        assert_eq!(responses[7]["id"], 8);
        assert_eq!(responses[7]["error"]["code"], -32602);
    }

    #[test]
    fn content_length_framing_roundtrips_and_validates_errors() {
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

        let mut input = Vec::new();
        input.extend(frame(&json!({
            "jsonrpc": "2.0",
            "id": "init-1",
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05" }
        })));
        input.extend(frame(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        })));
        input.extend(frame(&json!({
            "jsonrpc": "2.0",
            "id": "bad-probe",
            "method": "tools/call",
            "params": {
                "name": "piulink_mac_probe",
                "arguments": { "host": "https://example.org/piulink/join#secret" }
            }
        })));
        input.extend(frame(&json!({
            "jsonrpc": "2.0",
            "id": "bad-method",
            "method": "resources/list"
        })));

        let mut out = Vec::new();
        serve_stream(Cursor::new(input), &mut out).unwrap();

        let mut reader = BufReader::new(Cursor::new(out));
        let mut responses = Vec::new();
        while let Some((mode, body)) = read_next_frame(&mut reader).unwrap() {
            assert_eq!(mode, FramingMode::ContentLength);
            responses.push(serde_json::from_str::<Value>(&body).unwrap());
        }

        assert_eq!(responses.len(), 3);
        assert_eq!(responses[0]["id"], "init-1");
        assert_eq!(responses[0]["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(responses[1]["id"], "bad-probe");
        assert_eq!(responses[1]["result"]["isError"], true);
        assert!(
            !responses[1]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("join#secret"),
            "probe error must never echo raw invite secret"
        );
        assert_eq!(responses[2]["id"], "bad-method");
        assert_eq!(responses[2]["error"]["code"], -32601);
    }

    #[test]
    fn framing_rejects_excessive_headers_without_blank_separator() {
        let mut too_many_headers = String::from("Content-Length: 2\r\n");
        for i in 0..MAX_MCP_HEADER_LINES {
            too_many_headers.push_str(&format!("X-Extra-{i}: value\r\n"));
        }
        too_many_headers.push_str("\r\n{}");

        let mut reader = BufReader::new(Cursor::new(too_many_headers.into_bytes()));
        let err = read_next_frame(&mut reader).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    }
}
