//! Built-in zero-dependency `stdio` Model Context Protocol (MCP) Server for `piulink-host mcp`.
//!
//! Supports both standard newline-delimited JSON-RPC 2.0 and `Content-Length:` framed JSON-RPC 2.0
//! over `stdin`/`stdout`, exposing strictly read-only Windows Host diagnostic tools.

use crate::cli;
use anyhow::Result;
use piulink_host_core::config::HostConfig;
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, ErrorKind, Write};

const MAX_MCP_LINE_BYTES: usize = 1024 * 1024;
const MAX_MCP_HEADER_LINES: usize = 32;
const MAX_MCP_BODY_BYTES: usize = 1024 * 1024;
const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Clone)]
pub struct McpContext {
    pub config: HostConfig,
    pub pipe_name: String,
    pub explicit_data_dir: bool,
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
                // Non-header garbage line in newline mode -> let JSON parser emit -32700.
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
    json!([
        {
            "name": "piulink_host_summary",
            "description": "Collect a comprehensive read-only diagnostic summary of the Windows PiuLink Host, including health verdict (overallStatus & findings), service/port state, active displays, virtual driver warnings, and stream log summary.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": readonly_annotations()
        },
        {
            "name": "piulink_host_check",
            "description": "Check Windows PiuLink Host readiness, structured health findings, derived ports, and LocalAccess Companion pipe status.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": readonly_annotations()
        },
        {
            "name": "piulink_host_doctor",
            "description": "Run Windows PiuLink Host environment diagnostics (GPU, streaming engine, loopback HTTP discovery, firewall/third-party security software rules, display readiness, Tailscale, LAN IPs, overallStatus, and findings).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": readonly_annotations()
        },
        {
            "name": "piulink_host_displays",
            "description": "Enumerate active physical and virtual displays on the Windows Host together with recent display recovery journal log lines.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "lines": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Maximum number of display-recovery.log tail lines to include (default: 20, max: 200)."
                    }
                },
                "additionalProperties": false
            },
            "annotations": readonly_annotations()
        },
        {
            "name": "piulink_host_stream_log",
            "description": "Read and summarize the tail of stream-host.log (encoder selection, capture route, mode updates, bitrate ACKs, warnings, and errors).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "lines": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 300,
                        "description": "Maximum number of stream-host.log tail lines to inspect (default: 60, max: 300)."
                    }
                },
                "additionalProperties": false
            },
            "annotations": readonly_annotations()
        },
        {
            "name": "piulink_host_logs",
            "description": "Query Windows PiuLink Host log entries filtered by log source and severity level.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": {
                        "type": "string",
                        "enum": ["all", "stream", "host", "prelogin", "crash", "recovery"],
                        "description": "Log source filter (default: all)."
                    },
                    "level": {
                        "type": "string",
                        "enum": ["all", "warn", "error"],
                        "description": "Minimum severity filter (default: all)."
                    },
                    "lines": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 500,
                        "description": "Maximum tail lines per log file (default: 50, max: 500)."
                    }
                },
                "additionalProperties": false
            },
            "annotations": readonly_annotations()
        },
        {
            "name": "piulink_host_vdev_status",
            "description": "Inspect virtual display (MttVDD), virtual microphone, virtual speaker, ViGEmBus driver states, and persisted MSI driver setup warnings.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": readonly_annotations()
        },
        {
            "name": "piulink_host_port",
            "description": "Inspect configured base HTTP port and all derived PiuLink Host TCP/UDP streaming and Companion ports.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": readonly_annotations()
        }
    ])
}

fn parse_optional_lines(args: Option<&Value>, default: usize, max: usize) -> std::result::Result<usize, String> {
    let Some(val) = args.and_then(|a| a.get("lines")) else {
        return Ok(default);
    };
    if val.is_null() {
        return Ok(default);
    }
    let Some(n) = val.as_u64() else {
        return Err("Parameter 'lines' must be an integer >= 1.".to_string());
    };
    if n < 1 {
        return Err("Parameter 'lines' must be >= 1.".to_string());
    }
    Ok((n as usize).min(max))
}

fn parse_optional_string<'a>(
    args: Option<&'a Value>,
    key: &str,
    default: &'a str,
) -> std::result::Result<String, String> {
    let Some(val) = args.and_then(|a| a.get(key)) else {
        return Ok(default.to_string());
    };
    if val.is_null() {
        return Ok(default.to_string());
    }
    let Some(s) = val.as_str() else {
        return Err(format!("Parameter '{key}' must be a string."));
    };
    Ok(s.trim().to_ascii_lowercase())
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

fn dispatch_tool_call(name: &str, args: Option<&Value>, ctx: &McpContext) -> std::result::Result<Value, (i32, String)> {
    match name {
        "piulink_host_summary" => {
            let report =
                cli::build_summary_report(&ctx.config, &ctx.pipe_name, ctx.explicit_data_dir);
            Ok(wrap_tool_payload(report.payload))
        }
        "piulink_host_check" => {
            let report =
                cli::build_check_report(&ctx.config, &ctx.pipe_name, ctx.explicit_data_dir);
            Ok(wrap_tool_payload(report.payload))
        }
        "piulink_host_doctor" => match cli::build_doctor_report(&ctx.config, ctx.explicit_data_dir) {
            Ok(report) => Ok(wrap_tool_payload(report.payload)),
            Err(err) => Ok(wrap_tool_error(err.to_string())),
        },
        "piulink_host_displays" => match parse_optional_lines(args, 20, 200) {
            Ok(max_lines) => Ok(wrap_tool_payload(cli::build_displays_json(
                &ctx.config,
                max_lines,
            ))),
            Err(err) => Err((-32602, err)),
        },
        "piulink_host_stream_log" => match parse_optional_lines(args, 60, 300) {
            Ok(max_lines) => Ok(wrap_tool_payload(cli::build_stream_log_json(
                &ctx.config,
                ctx.explicit_data_dir,
                max_lines,
            ))),
            Err(err) => Err((-32602, err)),
        },
        "piulink_host_logs" => {
            let max_lines = parse_optional_lines(args, 50, 500).map_err(|e| (-32602, e))?;
            let source = parse_optional_string(args, "source", "all").map_err(|e| (-32602, e))?;
            let level = parse_optional_string(args, "level", "all").map_err(|e| (-32602, e))?;
            match cli::build_logs_entries(
                &ctx.config,
                ctx.explicit_data_dir,
                &source,
                &level,
                max_lines,
            ) {
                Ok(entries) => Ok(wrap_tool_payload(json!({
                    "source": source,
                    "level": level,
                    "count": entries.len(),
                    "entries": entries,
                }))),
                Err(err) => Err((-32602, err)),
            }
        }
        "piulink_host_vdev_status" => Ok(wrap_tool_payload(cli::build_vdev_status_json(
            &ctx.config,
            &ctx.pipe_name,
            ctx.explicit_data_dir,
        ))),
        "piulink_host_port" => Ok(wrap_tool_payload(cli::build_port_json(&ctx.config))),
        other => Err((-32602, format!("Unknown tool '{other}'"))),
    }
}

pub fn handle_jsonrpc_message(raw: &str, ctx: &McpContext) -> Option<Value> {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(err) => return Some(jsonrpc_error(Value::Null, -32700, format!("Parse error: {err}"))),
    };
    if let Value::Array(items) = &parsed {
        if items.is_empty() {
            return Some(jsonrpc_error(Value::Null, -32600, "Invalid Request: empty batch"));
        }
        let replies: Vec<_> = items.iter().filter_map(|item| handle_one(item, ctx)).collect();
        return (!replies.is_empty()).then_some(Value::Array(replies));
    }
    handle_one(&parsed, ctx)
}

fn handle_one(parsed: &Value, ctx: &McpContext) -> Option<Value> {
    let Some(obj) = parsed.as_object() else {
        return Some(jsonrpc_error(Value::Null, -32600, "Invalid Request: expected JSON object"));
    };
    let has_id = obj.contains_key("id");
    let id = obj.get("id").cloned().unwrap_or(Value::Null);
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return if has_id {
            Some(jsonrpc_error(id, -32600, "Invalid Request: jsonrpc must be '2.0'"))
        } else {
            None
        };
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return if has_id {
            Some(jsonrpc_error(id, -32600, "Invalid Request: missing 'method'"))
        } else {
            None
        };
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
                        "name": "piulink-host",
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
                return Some(jsonrpc_error(id, -32602, "Invalid params: missing tool 'name'"));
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
        _ => Some(jsonrpc_error(id, -32601, format!("Method not found: {method}"))),
    }
}

pub fn serve_mcp_stream<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    ctx: &McpContext,
) -> Result<()> {
    while let Some((mode, raw)) = read_next_frame(&mut reader)? {
        if let Some(response) = handle_jsonrpc_message(&raw, ctx) {
            write_frame(&mut writer, mode, &response)?;
        }
    }
    Ok(())
}

pub fn run_mcp_stdio(ctx: &McpContext) -> Result<u8> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = stdout.lock();
    serve_mcp_stream(reader, writer, ctx)?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use uuid::Uuid;

    fn make_test_ctx() -> (std::path::PathBuf, McpContext) {
        let dir = std::env::temp_dir().join(format!(
            "piulink-host-mcp-test-{}",
            Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::write(
            dir.join("logs").join("stream-host.log"),
            "INFO Video encoder selected: nvenc (hevc)\nWARN High encode latency\nERROR Frame capture timeout\n",
        )
        .unwrap();
        let ctx = McpContext {
            config: HostConfig::new(dir.clone()),
            pipe_name: format!("ATIPiuLabs.PiuLink.McpTest.{}", Uuid::new_v4().simple()),
            explicit_data_dir: true,
        };
        (dir, ctx)
    }

    #[test]
    fn mcp_newline_framing_handles_initialize_notification_ping_list_and_calls() {
        let (dir, ctx) = make_test_ctx();
        let input = [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"piulink_host_port","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"piulink_host_logs","arguments":{"source":"stream","level":"warn","lines":10}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"piulink_host_stream_log","arguments":{"lines":20}}}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"piulink_host_vdev_status"}}"#,
            r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"piulink_host_displays","arguments":{"lines":5}}}"#,
            r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"unknown_tool"}}"#,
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

        // Notification must NOT emit a response, so 10 inputs -> 9 responses.
        assert_eq!(responses.len(), 9);
        assert_eq!(responses[0]["id"], 1);
        assert_eq!(responses[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(responses[0]["result"]["serverInfo"]["name"], "piulink-host");

        assert_eq!(responses[1]["id"], 2);
        assert_eq!(responses[1]["result"], json!({}));

        assert_eq!(responses[2]["id"], 3);
        let tools = responses[2]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 8);
        let expected_names = [
            "piulink_host_summary",
            "piulink_host_check",
            "piulink_host_doctor",
            "piulink_host_displays",
            "piulink_host_stream_log",
            "piulink_host_logs",
            "piulink_host_vdev_status",
            "piulink_host_port",
        ];
        for (tool, expected) in tools.iter().zip(expected_names.iter()) {
            assert_eq!(tool["name"], *expected);
            assert_eq!(tool["annotations"]["readOnlyHint"], true);
        }

        assert_eq!(responses[3]["id"], 4);
        assert_eq!(responses[3]["result"]["isError"], false);
        let port_text = responses[3]["result"]["content"][0]["text"].as_str().unwrap();
        let port_json: Value = serde_json::from_str(port_text).unwrap();
        assert_eq!(port_json["http"], 48989);
        assert_eq!(port_json["companion"], 48011);

        assert_eq!(responses[4]["id"], 5);
        let logs_json: Value = serde_json::from_str(
            responses[4]["result"]["content"][0]["text"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(logs_json["count"], 2);

        assert_eq!(responses[5]["id"], 6);
        let slog_json: Value = serde_json::from_str(
            responses[5]["result"]["content"][0]["text"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(slog_json["found"], true);

        assert_eq!(responses[6]["id"], 7);
        assert_eq!(responses[6]["result"]["isError"], false);

        assert_eq!(responses[7]["id"], 8);
        assert_eq!(responses[7]["result"]["isError"], false);

        assert_eq!(responses[8]["id"], 9);
        assert_eq!(responses[8]["error"]["code"], -32602);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_handles_mixed_batches_and_suppresses_notification_only_frames() {
        let (dir, ctx) = make_test_ctx();
        let body = r#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","id":2,"method":"ping"}]"#;
        let framed = format!("Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        let mut out = Vec::new();
        serve_mcp_stream(Cursor::new(framed.into_bytes()), &mut out, &ctx).unwrap();
        let mut input = BufReader::new(Cursor::new(out));
        let (mode, body) = read_next_frame(&mut input).unwrap().unwrap();
        assert_eq!(mode, FramingMode::ContentLength);
        let reply: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(reply.as_array().unwrap().len(), 2);
        assert_eq!(reply[1]["id"], 2);
        assert!(handle_jsonrpc_message(r#"[{"jsonrpc":"2.0","method":"notifications/initialized"}]"#, &ctx).is_none());
        assert_eq!(handle_jsonrpc_message("[]", &ctx).unwrap()["error"]["code"], -32600);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mcp_content_length_framing_roundtrips_cleanly() {
        let (dir, ctx) = make_test_ctx();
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
    fn mcp_framing_rejects_excessive_headers_without_blank_separator() {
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
