use super::{doctor_bundle::redact_bundle_json, outln, print_json, Error, USAGE};
use serde_json::json;
use std::path::PathBuf;

pub(super) fn client_local_data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| {
        PathBuf::from(base)
            .join("ATIPiu Labs")
            .join("PiuLink Client")
    })
}

pub(super) fn hud_log_path() -> Option<PathBuf> {
    client_local_data_dir().map(|base| base.join("logs").join("stream-hud.jsonl"))
}

pub(super) struct HudLogData {
    pub(super) exists: bool,
    pub(super) records: Vec<serde_json::Value>,
    pub(super) latest: Option<serde_json::Value>,
}

pub(super) fn hud_latest_summary(record: &serde_json::Value) -> serde_json::Value {
    let mut summary = json!({
        "width": record.get("width").cloned().unwrap_or(serde_json::Value::Null),
        "height": record.get("height").cloned().unwrap_or(serde_json::Value::Null),
        "codec": record.get("codec").cloned().unwrap_or(serde_json::Value::Null),
        "received_fps": record.get("received_fps").cloned().unwrap_or(serde_json::Value::Null),
        "rendered_fps": record.get("rendered_fps").cloned().unwrap_or(serde_json::Value::Null),
        "bitrate_mbps": record.get("bitrate_mbps").cloned().unwrap_or(serde_json::Value::Null),
        "rtt_ms": record.get("rtt_ms").cloned().unwrap_or(serde_json::Value::Null),
        "host_encode_ms": record.get("host_encode_ms").cloned().unwrap_or(serde_json::Value::Null),
        "avg_decode_ms": record.get("avg_decode_ms").cloned().unwrap_or(serde_json::Value::Null),
        "queue_render_ms": record.get("queue_render_ms").cloned().unwrap_or(serde_json::Value::Null),
    });
    if let Some(ts_ms) = record.get("ts_ms") {
        summary["ts_ms"] = ts_ms.clone();
    }
    summary
}

pub(super) fn read_hud_log_file(path: &std::path::Path, max_lines: usize) -> HudLogData {
    let mut file = match std::fs::OpenOptions::new()
        .read(true)
        .open(path)
    {
        Ok(file) => file,
        Err(_) => {
            return HudLogData {
                exists: false,
                records: Vec::new(),
                latest: None,
            };
        }
    };
    let file_len = match file.metadata() {
        Ok(meta) => meta.len(),
        Err(_) => {
            return HudLogData {
                exists: false,
                records: Vec::new(),
                latest: None,
            };
        }
    };
    if max_lines == 0 || file_len == 0 {
        return HudLogData {
            exists: true,
            records: Vec::new(),
            latest: None,
        };
    }

    use std::io::{Read as _, Seek as _, SeekFrom};
    const MAX_HUD_TAIL_BYTES: u64 = 4 * 1024 * 1024;
    let mut window = (max_lines.saturating_mul(1024)).clamp(64 * 1024, MAX_HUD_TAIL_BYTES as usize) as u64;
    let content = loop {
        let offset = file_len.saturating_sub(window);
        if file.seek(SeekFrom::Start(offset)).is_err() {
            return HudLogData {
                exists: true,
                records: Vec::new(),
                latest: None,
            };
        }
        let read_len = (file_len - offset) as usize;
        let mut buf = Vec::with_capacity(read_len);
        if (&mut file).take(read_len as u64).read_to_end(&mut buf).is_err() {
            return HudLogData {
                exists: true,
                records: Vec::new(),
                latest: None,
            };
        }
        let slice = if offset > 0 {
            match buf.iter().position(|&b| b == b'\n') {
                Some(pos) => &buf[pos + 1..],
                None => &[][..],
            }
        } else {
            buf.as_slice()
        };
        let non_empty_lines = slice
            .split(|&b| b == b'\n')
            .filter(|line| line.iter().any(|b| !b.is_ascii_whitespace()))
            .count();
        if non_empty_lines >= max_lines || offset == 0 || window >= MAX_HUD_TAIL_BYTES {
            break String::from_utf8_lossy(slice).into_owned();
        }
        window = (window.saturating_mul(2)).min(MAX_HUD_TAIL_BYTES);
    };
    let tail: Vec<&str> = content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .rev()
        .take(max_lines)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let records: Vec<serde_json::Value> = tail
        .into_iter()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .collect();
    let latest = records.last().map(hud_latest_summary);
    HudLogData {
        exists: true,
        records,
        latest,
    }
}

pub(super) fn format_hud_summary_line(latest: &serde_json::Value) -> String {
    let w = latest["width"].as_u64().unwrap_or(0);
    let h = latest["height"].as_u64().unwrap_or(0);
    let codec = latest["codec"].as_str().unwrap_or("unknown");
    let recv_fps = latest["received_fps"].as_f64().unwrap_or(0.0);
    let render_fps = latest["rendered_fps"].as_f64().unwrap_or(0.0);
    let bitrate = latest["bitrate_mbps"].as_f64().unwrap_or(0.0);
    let rtt = latest["rtt_ms"].as_u64().unwrap_or(0);
    let enc = latest["host_encode_ms"].as_f64().unwrap_or(0.0);
    let dec = latest["avg_decode_ms"].as_f64().unwrap_or(0.0);
    let q = latest["queue_render_ms"].as_f64().unwrap_or(0.0);
    format!(
        "{w}x{h} {codec} | recv={recv_fps:.1}fps render={render_fps:.1}fps | {bitrate:.2} Mbps | rtt={rtt}ms enc={enc:.2}ms dec={dec:.2}ms q={q:.2}ms"
    )
}

pub(super) fn hud_log_cmd(options: &[&str], json_output: bool) -> Result<(), Error> {
    let mut lines: usize = 20;
    let mut i = 0;
    while i < options.len() {
        if options[i] == "--lines" {
            let Some(val) = options.get(i + 1) else {
                return Err(Error::Usage("Option --lines requires a positive integer.".into()));
            };
            lines = val
                .parse::<usize>()
                .ok()
                .filter(|&n| n > 0)
                .map(|n| n.min(200))
                .ok_or_else(|| Error::Usage("Option --lines requires a positive integer.".into()))?;
            i += 2;
        } else if options[i] == "--json" {
            i += 1;
        } else {
            return Err(Error::Usage(USAGE.into()));
        }
    }

    let report = hud_log_report_json(lines);
    if json_output {
        print_json(&report)
    } else if !report["exists"].as_bool().unwrap_or(false) {
        outln(format_args!(
            "No stream HUD log found ({}).",
            report["path"].as_str().unwrap_or("LOCALAPPDATA unavailable")
        ))
    } else if !report["latest"].is_null() {
        outln(format_args!(
            "Latest HUD ({} records): {}",
            report["count"].as_u64().unwrap_or(0),
            format_hud_summary_line(&report["latest"])
        ))
    } else {
        outln(format_args!("Stream HUD log exists but has no valid JSONL records."))
    }
}

pub(crate) fn hud_log_report_json(lines: usize) -> serde_json::Value {
    let clamped = lines.clamp(1, 200);
    let path = hud_log_path();
    let data = match path.as_deref() {
        Some(p) => read_hud_log_file(p, clamped),
        None => HudLogData {
            exists: false,
            records: Vec::new(),
            latest: None,
        },
    };
    let path_str = path.as_ref().map(|p| p.display().to_string());
    redact_bundle_json(json!({
        "path": path_str,
        "exists": data.exists,
        "count": data.records.len(),
        "latest": data.latest,
        "records": data.records,
    }))
}

pub(super) struct TraceFilesSummary {
    pub(super) latest_path: Option<PathBuf>,
    pub(super) file_count: usize,
    pub(super) total_bytes: u64,
    pub(super) files: Vec<PathBuf>,
}

pub(super) fn is_stream_trace_filename(name: &str) -> bool {
    name == "stream-trace.jsonl"
        || name == "stream-trace.jsonl.1"
        || (name.starts_with("stream-trace-")
            && (name.ends_with(".jsonl") || name.ends_with(".jsonl.1")))
}

pub(super) fn collect_stream_trace_files(logs_dir: &std::path::Path) -> TraceFilesSummary {
    let Ok(entries) = std::fs::read_dir(logs_dir) else {
        return TraceFilesSummary {
            latest_path: None,
            file_count: 0,
            total_bytes: 0,
            files: Vec::new(),
        };
    };
    let mut matched: Vec<(std::time::SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name_str = name.to_str()?;
            if !is_stream_trace_filename(name_str) {
                return None;
            }
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            Some((mtime, meta.len(), entry.path()))
        })
        .collect();
    matched.sort_by(|a, b| b.0.cmp(&a.0));
    let total_bytes = matched.iter().map(|(_, len, _)| *len).sum();
    let newest_non_empty_primary = matched
        .iter()
        .find(|(_, len, p)| *len > 0 && p.extension().and_then(|e| e.to_str()) == Some("jsonl"));
    let newest_non_empty_any = matched.iter().find(|(_, len, _)| *len > 0);
    let latest_path = match (newest_non_empty_primary, newest_non_empty_any) {
        (Some(primary), Some(any)) => {
            // Prefer a rotated `.jsonl.1` over `.jsonl` when it is genuinely newer (> 1s),
            // while keeping `.jsonl` preferred when both are written in the same tick.
            let any_significantly_newer = any
                .0
                .duration_since(primary.0)
                .is_ok_and(|delta| delta > std::time::Duration::from_secs(1));
            if any_significantly_newer {
                Some(any.2.clone())
            } else {
                Some(primary.2.clone())
            }
        }
        (None, Some(any)) => Some(any.2.clone()),
        _ => matched.first().map(|(_, _, p)| p.clone()),
    };
    let files = matched.into_iter().map(|(_, _, p)| p).collect::<Vec<_>>();
    TraceFilesSummary {
        latest_path,
        file_count: files.len(),
        total_bytes,
        files,
    }
}

pub(super) fn trace_status_json() -> serde_json::Value {
    let env_enabled = std::env::var("PIULINK_STREAM_TRACE")
        .ok()
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "on" | "ON"));
    let Some(base) = client_local_data_dir() else {
        return json!({
            "enabled": env_enabled,
            "envOverride": env_enabled,
            "flagExists": false,
            "flagPath": serde_json::Value::Null,
            "logPath": serde_json::Value::Null,
            "fileCount": 0,
            "logBytes": 0,
        });
    };
    let flag_path = base.join("debug-trace.flag");
    let logs_dir = base.join("logs");
    let scan = collect_stream_trace_files(&logs_dir);
    let display_log_path = scan
        .latest_path
        .unwrap_or_else(|| logs_dir.join("stream-trace-<pid>.jsonl"));
    let flag_exists = flag_path.exists();
    json!({
        "enabled": flag_exists || env_enabled,
        "envOverride": env_enabled,
        "flagExists": flag_exists,
        "flagPath": flag_path.display().to_string(),
        "logPath": display_log_path.display().to_string(),
        "fileCount": scan.file_count,
        "logBytes": scan.total_bytes,
    })
}

pub(super) fn apply_trace_mode_in_dir(base: &std::path::Path, mode: &str) -> Result<(), Error> {
    let flag_path = base.join("debug-trace.flag");
    let logs_dir = base.join("logs");
    match mode {
        "on" | "enable" | "1" => {
            std::fs::create_dir_all(base)
                .map_err(|e| Error::Operation(format!("无法创建配置目录：{e}")))?;
            std::fs::write(&flag_path, "1\n")
                .map_err(|e| Error::Operation(format!("无法开启详细串流日志：{e}")))?;
        }
        "off" | "disable" | "0" => {
            if let Err(e) = std::fs::remove_file(&flag_path) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    return Err(Error::Operation(format!("无法关闭详细串流日志：{e}")));
                }
            }
        }
        "clear" => {
            let mut failures = Vec::new();
            for file in collect_stream_trace_files(&logs_dir).files {
                if let Err(e) = std::fs::remove_file(&file) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        failures.push(format!("{}: {e}", file.display()));
                    }
                }
            }
            if !failures.is_empty() {
                return Err(Error::Operation(format!(
                    "无法清理部分串流日志：{}",
                    failures.join("; ")
                )));
            }
        }
        "status" => {}
        _ => {
            return Err(Error::Usage(
                "Usage: piulink trace <on|off|status|clear> [--json]".into(),
            ));
        }
    }
    Ok(())
}

pub(super) fn handle_trace_command(mode: &str, json_output: bool) -> Result<(), Error> {
    let base = client_local_data_dir()
        .ok_or_else(|| Error::Operation("无法定位 LOCALAPPDATA 目录。".into()))?;
    apply_trace_mode_in_dir(&base, mode)?;
    let status = trace_status_json();
    if json_output {
        print_json(&status)?;
    } else {
        outln(format_args!(
            "stream-trace: {}\nlog: {} ({} files, {} bytes)",
            if status["enabled"].as_bool().unwrap_or(false) { "ON" } else { "OFF" },
            status["logPath"].as_str().unwrap_or(""),
            status["fileCount"].as_u64().unwrap_or(0),
            status["logBytes"].as_u64().unwrap_or(0),
        ))?;
    }
    Ok(())
}

pub(super) fn trace_log_cmd(options: &[&str], json_output: bool) -> Result<(), Error> {
    let mut lines: usize = 30;
    let mut i = 0;
    while i < options.len() {
        if options[i] == "--lines" {
            let Some(val) = options.get(i + 1) else {
                return Err(Error::Usage("Option --lines requires a positive integer.".into()));
            };
            lines = val
                .parse::<usize>()
                .ok()
                .filter(|&n| n > 0)
                .map(|n| n.min(200))
                .ok_or_else(|| Error::Usage("Option --lines requires a positive integer.".into()))?;
            i += 2;
        } else {
            return Err(Error::Usage(USAGE.into()));
        }
    }
    let report = trace_log_report_json(lines);
    if json_output {
        print_json(&report)
    } else if report["count"].as_u64().unwrap_or(0) == 0 {
        outln(format_args!("No stream trace records found."))
    } else {
        if let Some(records) = report["records"].as_array() {
            for rec in records {
                outln(format_args!("{rec}"))?;
            }
        }
        Ok(())
    }
}

pub(super) fn trace_log_report_json_from_dir(
    logs_dir: &std::path::Path,
    lines: usize,
) -> serde_json::Value {
    let clamped = lines.clamp(1, 200);
    let scan = collect_stream_trace_files(logs_dir);
    let mut chosen_path = scan.latest_path.clone();
    let mut records: Vec<serde_json::Value> = Vec::new();

    if let Some(ref primary) = chosen_path {
        records = read_hud_log_file(primary, clamped).records;
        if records.is_empty() {
            for candidate in &scan.files {
                if candidate == primary {
                    continue;
                }
                let fallback = read_hud_log_file(candidate, clamped).records;
                if !fallback.is_empty() {
                    chosen_path = Some(candidate.clone());
                    records = fallback;
                    break;
                }
            }
        } else if records.len() < clamped
            && primary.extension().and_then(|e| e.to_str()) == Some("jsonl")
        {
            let rotated = PathBuf::from(format!("{}.1", primary.display()));
            if rotated.is_file() {
                let need = clamped - records.len();
                let mut older = read_hud_log_file(&rotated, need).records;
                older.extend(records);
                records = older;
            }
        }
    }

    let latest_str = chosen_path.as_ref().map(|p| p.display().to_string());
    redact_bundle_json(json!({
        "latestPath": latest_str,
        "fileCount": scan.file_count,
        "totalBytes": scan.total_bytes,
        "count": records.len(),
        "records": records,
    }))
}

pub(crate) fn trace_log_report_json(lines: usize) -> serde_json::Value {
    match client_local_data_dir() {
        Some(base) => trace_log_report_json_from_dir(&base.join("logs"), lines),
        None => redact_bundle_json(json!({
            "latestPath": serde_json::Value::Null,
            "fileCount": 0,
            "totalBytes": 0,
            "count": 0,
            "records": [],
        })),
    }
}
