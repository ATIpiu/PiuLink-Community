use super::{emit_usage_error, extract_flag_value, parse_lines_arg, take_bool_flag, Result};
use anyhow::bail;
use piulink_host_core::companion::{
    build_host_diagnostics_upload_payload, collect_host_log_tail_events_for_config,
    upload_diagnostics_payload, DEFAULT_DIAGNOSTICS_ENDPOINTS,
};
use piulink_host_core::config::HostConfig;
use piulink_host_core::diagnostics::HostDiagnosticsService;
use piulink_host_core::shared_text::local_data_dir;
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StreamLogSummary {
    pub(super) last_encoder: Option<String>,
    pub(super) last_capture_route: Option<String>,
    pub(super) last_mode_update: Option<String>,
    pub(super) last_bitrate_ack: Option<String>,
    pub(super) errors: Vec<String>,
    pub(super) warnings: Vec<String>,
}

pub(super) fn summarize_stream_log_lines(lines: &[String]) -> StreamLogSummary {
    let mut summary = StreamLogSummary::default();
    for line in lines {
        if line.contains("Video encoder selected:") {
            summary.last_encoder = Some(line.clone());
        }
        if line.contains("Video capture route:") {
            summary.last_capture_route = Some(line.clone());
        }
        if line.contains("Video capture mode updated")
            || line.contains("Video capture switch")
            || line.contains("Sent desktop frame 1:")
        {
            summary.last_mode_update = Some(line.clone());
        }
        if line.contains("Live encoder bitrate ACK") {
            summary.last_bitrate_ack = Some(line.clone());
        }
        if line.contains("Error:") || line.contains("ERROR") || line.contains("FAIL") {
            summary.errors.push(line.clone());
        }
        if line.contains("WARN") || line.contains("Reopening desktop capture") {
            summary.warnings.push(line.clone());
        }
    }
    summary
}

pub(super) fn locate_stream_log_path(config: &HostConfig, explicit_data_dir: bool) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if !explicit_data_dir {
        #[cfg(windows)]
        {
            candidates.push(
                local_data_dir()
                    .join("ATIPiu Labs")
                    .join("PiuLink Host")
                    .join("logs")
                    .join("stream-host.log"),
            );
            if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
                let p = PathBuf::from(local_app_data)
                    .join("ATIPiu Labs")
                    .join("PiuLink Host")
                    .join("logs")
                    .join("stream-host.log");
                if !candidates.contains(&p) {
                    candidates.push(p);
                }
            }
            if let Some(program_data) = std::env::var_os("ProgramData") {
                candidates.push(
                    PathBuf::from(program_data)
                        .join("PiuLink")
                        .join("logs")
                        .join("stream-host.log"),
                );
            }
        }
    }
    candidates.push(config.root_dir.join("logs").join("stream-host.log"));
    candidates.push(config.root_dir.join("stream-host.log"));
    candidates.into_iter().find(|p| p.is_file())
}

pub(super) fn print_stream_log_summary(path: Option<&PathBuf>, line_count: usize, summary: &StreamLogSummary) {
    match path {
        Some(p) => cli_println!("Stream log: {} (parsed {} lines)", piulink_host_core::companion::redact_diag_line(&p.display().to_string()), line_count),
        None => {
            cli_println!("Stream log: not found");
            return;
        }
    }
    if let Some(v) = &summary.last_encoder {
        cli_println!("  Last encoder: {v}");
    }
    if let Some(v) = &summary.last_capture_route {
        cli_println!("  Last capture route: {v}");
    }
    if let Some(v) = &summary.last_mode_update {
        cli_println!("  Last mode update: {v}");
    }
    if let Some(v) = &summary.last_bitrate_ack {
        cli_println!("  Last bitrate ACK: {v}");
    }
    cli_println!(
        "  Errors: {} | Warnings: {}",
        summary.errors.len(),
        summary.warnings.len()
    );
    for err in summary.errors.iter().rev().take(5).rev() {
        cli_println!("    [ERR] {err}");
    }
    for warn in summary.warnings.iter().rev().take(5).rev() {
        cli_println!("    [WARN] {warn}");
    }
}

pub(crate) fn build_stream_log_json(
    config: &HostConfig,
    explicit_data_dir: bool,
    max_lines: usize,
) -> serde_json::Value {
    let path = locate_stream_log_path(config, explicit_data_dir);
    let lines = path
        .as_deref()
        .and_then(|p| read_tail_lines(p, max_lines).ok())
        .unwrap_or_default();
    let summary = summarize_stream_log_lines(&lines);
    serde_json::json!({
        "path": path.as_ref().map(|p| piulink_host_core::companion::redact_diag_line(&p.display().to_string())),
        "found": path.is_some(),
        "lineCount": lines.len(),
        "summary": summary,
        "lines": lines,
    })
}

pub(crate) fn build_logs_entries(
    config: &HostConfig,
    explicit_data_dir: bool,
    source_filter: &str,
    level_filter: &str,
    max_lines: usize,
) -> std::result::Result<Vec<serde_json::Value>, String> {
    if !matches!(
        source_filter,
        "all" | "stream" | "host" | "prelogin" | "crash" | "recovery"
    ) {
        return Err(format!(
            "Invalid --source '{source_filter}': expected all|stream|host|prelogin|crash|recovery."
        ));
    }
    if !matches!(level_filter, "all" | "warn" | "warning" | "error") {
        return Err(format!(
            "Invalid --level '{level_filter}': expected all|warn|error."
        ));
    }
    let sources = collect_host_log_sources(config, explicit_data_dir, source_filter);
    let mut entries: Vec<serde_json::Value> = Vec::new();
    for (source_label, path) in sources {
        let filtered_lines = match read_tail_lines_filtered(&path, max_lines, |line| {
            let lvl = classify_host_log_level(line, &source_label);
            matches_level_filter(lvl, level_filter)
        }) {
            Ok(lines) => lines,
            Err(err) => {
                if err
                    .downcast_ref::<io::Error>()
                    .is_some_and(|io_err| io_err.kind() == io::ErrorKind::NotFound)
                {
                    continue;
                }
                return Err(format!(
                    "Failed to read host log '{source_label}' ({}): {err}",
                    piulink_host_core::companion::redact_diag_line(&path.display().to_string())
                ));
            }
        };
        for line in filtered_lines {
            let lvl = classify_host_log_level(&line, &source_label);
            entries.push(serde_json::json!({
                "source": source_label,
                "level": lvl,
                "line": line,
            }));
        }
    }
    Ok(entries)
}

fn matches_level_filter(level: &str, level_filter: &str) -> bool {
    match level_filter {
        "error" => level == "error",
        "warn" | "warning" => level == "error" || level == "warn",
        _ => true,
    }
}

fn explicit_log_level_tag(line: &str) -> Option<&'static str> {
    let mut rest = line.trim_start();
    // Strip optional leading bracketed timestamp like `[2026-12-25 10:00:01] `
    if let Some(after_open) = rest.strip_prefix('[') {
        if let Some((inside, after_close)) = after_open.split_once(']') {
            let trimmed_inside = inside.trim();
            let looks_like_timestamp = trimmed_inside
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit());
            if looks_like_timestamp {
                rest = after_close.trim_start();
            }
        }
    } else if rest.len() >= 10
        && rest.as_bytes()[0].is_ascii_digit()
        && rest.as_bytes().get(4) == Some(&b'-')
        && rest.as_bytes().get(7) == Some(&b'-')
    {
        // Strip optional ISO-style timestamp (`2026-12-25T10:00:01Z ` or `2026-12-25 10:00:01 `)
        if let Some((_, after_date)) = rest.split_once(char::is_whitespace) {
            let after_date = after_date.trim_start();
            if after_date
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
            {
                if let Some((_, after_time)) = after_date.split_once(char::is_whitespace) {
                    rest = after_time.trim_start();
                }
            } else {
                rest = after_date;
            }
        }
    }

    let token = rest.split_whitespace().next()?;
    let cleaned = token
        .trim_matches(|c| matches!(c, '[' | ']' | '(' | ')' | ':' | ','));
    match cleaned.to_ascii_uppercase().as_str() {
        "ERROR" | "ERR" | "FATAL" => Some("error"),
        "WARN" | "WARNING" => Some("warn"),
        "INFO" | "DEBUG" | "TRACE" => Some("info"),
        _ => None,
    }
}

pub(super) fn classify_host_log_level(line: &str, source: &str) -> &'static str {
    if source == "service-crash.log" || source == "last-launch-error.log" {
        return "error";
    }
    if let Some(explicit) = explicit_log_level_tag(line) {
        return explicit;
    }
    let upper = line.to_ascii_uppercase();
    if upper.contains("ERROR")
        || upper.contains("PANIC")
        || upper.contains("CRASH")
        || upper.contains("EXCEPTION")
        || upper.contains("FATAL")
        || upper.contains("FAILED")
        || upper.contains(" FAIL ")
        || upper.starts_with("FAIL ")
        || line.contains("Error:")
    {
        "error"
    } else if upper.contains("WARN") || line.contains("Reopening desktop capture") {
        "warn"
    } else {
        "info"
    }
}

pub(super) fn push_unique_log_candidate(
    list: &mut Vec<(String, PathBuf)>,
    label: &str,
    path: PathBuf,
) {
    if path.is_file() && !list.iter().any(|(_, existing)| existing == &path) {
        list.push((label.to_string(), path));
    }
}

pub(super) fn collect_host_log_sources(
    config: &HostConfig,
    explicit_data_dir: bool,
    source_filter: &str,
) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let want_all = source_filter == "all";

    if want_all || source_filter == "recovery" {
        push_unique_log_candidate(
            &mut out,
            "display-recovery.log",
            config.root_dir.join("display-recovery.log"),
        );
        push_unique_log_candidate(
            &mut out,
            "last-launch-error.log",
            config.root_dir.join("last-launch-error.log"),
        );
    }

    if want_all || source_filter == "stream" {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if !explicit_data_dir {
            #[cfg(windows)]
            {
                candidates.push(
                    local_data_dir()
                        .join("ATIPiu Labs")
                        .join("PiuLink Host")
                        .join("logs")
                        .join("stream-host.log"),
                );
                if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
                    let p = PathBuf::from(local_app_data)
                        .join("ATIPiu Labs")
                        .join("PiuLink Host")
                        .join("logs")
                        .join("stream-host.log");
                    if !candidates.contains(&p) {
                        candidates.push(p);
                    }
                }
                if let Some(program_data) = std::env::var_os("ProgramData") {
                    candidates.push(
                        PathBuf::from(program_data)
                            .join("PiuLink")
                            .join("logs")
                            .join("stream-host.log"),
                    );
                }
            }
        }
        candidates.push(config.root_dir.join("logs").join("stream-host.log"));
        candidates.push(config.root_dir.join("stream-host.log"));

        for primary in candidates {
            let rotated = primary.with_file_name("stream-host.log.1");
            if primary.is_file() || rotated.is_file() {
                push_unique_log_candidate(&mut out, "stream-host.log.1", rotated);
                push_unique_log_candidate(&mut out, "stream-host.log", primary);
                break;
            }
        }
    }

    if want_all || source_filter == "host" {
        let mut candidates = vec![
            config.root_dir.join("logs").join("host.log"),
            config.root_dir.join("host.log"),
        ];
        if !explicit_data_dir {
            #[cfg(windows)]
            {
                candidates.push(
                    local_data_dir()
                        .join("ATIPiu Labs")
                        .join("PiuLink Host")
                        .join("logs")
                        .join("host.log"),
                );
                if let Some(pd) = std::env::var_os("ProgramData").map(PathBuf::from) {
                    candidates.push(pd.join("PiuLink").join("logs").join("host.log"));
                    candidates.push(pd.join("PiuLink").join("host.log"));
                }
            }
        }
        for c in candidates {
            let rotated = c.with_file_name("host.log.1");
            if c.is_file() || rotated.is_file() {
                push_unique_log_candidate(&mut out, "host.log.1", rotated);
                push_unique_log_candidate(&mut out, "host.log", c);
                break;
            }
        }
    }

    if want_all || source_filter == "prelogin" {
        let mut candidates = vec![
            config.root_dir.join("logs").join("prelogin-host.log"),
            config.root_dir.join("prelogin-host.log"),
        ];
        if !explicit_data_dir {
            #[cfg(windows)]
            if let Some(pd) = std::env::var_os("ProgramData").map(PathBuf::from) {
                candidates.push(pd.join("PiuLink").join("logs").join("prelogin-host.log"));
                candidates.push(pd.join("PiuLink").join("prelogin-host.log"));
            }
        }
        for c in candidates {
            let rotated = c.with_file_name("prelogin-host.log.1");
            if c.is_file() || rotated.is_file() {
                push_unique_log_candidate(&mut out, "prelogin-host.log.1", rotated);
                push_unique_log_candidate(&mut out, "prelogin-host.log", c);
                break;
            }
        }
    }

    if want_all || source_filter == "crash" {
        let mut candidates = vec![
            config.root_dir.join("service-crash.log"),
            config.root_dir.join("logs").join("service-crash.log"),
        ];
        if !explicit_data_dir {
            #[cfg(windows)]
            if let Some(pd) = std::env::var_os("ProgramData").map(PathBuf::from) {
                candidates.push(pd.join("PiuLink").join("service-crash.log"));
                candidates.push(pd.join("PiuLink").join("logs").join("service-crash.log"));
            }
        }
        for c in candidates {
            if c.is_file() {
                push_unique_log_candidate(&mut out, "service-crash.log", c);
                break;
            }
        }
    }

    out
}

pub(super) fn read_tail_lines(path: &std::path::Path, max_lines: usize) -> Result<Vec<String>> {
    read_tail_lines_filtered(path, max_lines, |_| true)
}

pub(super) fn read_tail_lines_filtered(
    path: &std::path::Path,
    max_lines: usize,
    mut predicate: impl FnMut(&str) -> bool,
) -> Result<Vec<String>> {
    use std::io::{Read, Seek, SeekFrom};
    if max_lines == 0 {
        return Ok(Vec::new());
    }
    let mut file = std::fs::File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len == 0 {
        return Ok(Vec::new());
    }
    const CHUNK_SIZE: u64 = 64 * 1024;
    const MAX_SCAN_BYTES: u64 = 2 * 1024 * 1024;

    let mut pos = file_len;
    let mut scanned = 0u64;
    let mut chunks: Vec<Vec<u8>> = Vec::new();
    let mut matched_complete_lines = 0usize;

    while pos > 0 && scanned < MAX_SCAN_BYTES {
        let to_read = pos.min(CHUNK_SIZE).min(MAX_SCAN_BYTES - scanned);
        pos -= to_read;
        scanned += to_read;
        file.seek(SeekFrom::Start(pos))?;
        let mut buf = vec![0u8; to_read as usize];
        file.read_exact(&mut buf)?;
        let chunk_text = String::from_utf8_lossy(&buf);
        let mut chunk_lines = chunk_text.lines();
        if pos > 0 && !buf.starts_with(b"\n") {
            let _ = chunk_lines.next();
        }
        for line in chunk_lines {
            if predicate(line) {
                matched_complete_lines += 1;
            }
        }
        chunks.push(buf);
        if matched_complete_lines > max_lines {
            break;
        }
    }

    chunks.reverse();
    let total_len: usize = chunks.iter().map(Vec::len).sum();
    let mut combined = Vec::with_capacity(total_len);
    for c in chunks {
        combined.extend_from_slice(&c);
    }
    let text = String::from_utf8_lossy(&combined);
    let mut lines: Vec<&str> = text.lines().collect();
    if pos > 0 && !lines.is_empty() {
        // Drop potentially split first line unless the read chunk started right after '\n'.
        if !combined.starts_with(b"\n") {
            lines.remove(0);
        }
    }
    let matched: Vec<String> = lines
        .into_iter()
        .filter(|line| predicate(line))
        .map(piulink_host_core::companion::redact_diag_line)
        .collect();
    let start = matched.len().saturating_sub(max_lines);
    Ok(matched[start..].to_vec())
}

pub(super) fn cmd_stream_log(args: &mut Vec<String>, as_json: bool, config: &HostConfig, explicit_data_dir: bool) -> Result<u8> {
    let Some(max_lines) = parse_lines_arg(args, 60, 300, as_json)? else {
        return Ok(64);
    };
        let path = locate_stream_log_path(config, explicit_data_dir);
    let lines = path
        .as_deref()
        .and_then(|p| read_tail_lines(p, max_lines).ok())
        .unwrap_or_default();
    let summary = summarize_stream_log_lines(&lines);
    if as_json {
        let payload = serde_json::json!({
            "path": path.as_ref().map(|p| piulink_host_core::companion::redact_diag_line(&p.display().to_string())),
            "found": path.is_some(),
            "lineCount": lines.len(),
            "summary": summary,
            "lines": lines,
        });
        cli_println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        print_stream_log_summary(path.as_ref(), lines.len(), &summary);
        if !lines.is_empty() {
            cli_println!("--- tail ({} lines) ---", lines.len());
            for line in &lines {
                cli_println!("{line}");
            }
        }
    }
    Ok(0)
}

pub(super) fn cmd_logs(args: &mut Vec<String>, as_json: bool, config: &HostConfig, explicit_data_dir: bool) -> Result<u8> {
    let source_filter = extract_flag_value(args, "--source")?
        .unwrap_or_else(|| "all".to_string())
        .to_ascii_lowercase();
    let level_filter = extract_flag_value(args, "--level")?
        .unwrap_or_else(|| "all".to_string())
        .to_ascii_lowercase();
    let Some(max_lines) = parse_lines_arg(args, 50, 500, as_json)? else {
        return Ok(64);
    };
    if args.len() > 1 {
        return emit_usage_error(
            &format!("Unexpected argument '{}'. Run `piulink-host --help`.", args[1]),
            as_json,
        );
    }
    if !matches!(
        source_filter.as_str(),
        "all" | "stream" | "host" | "prelogin" | "crash" | "recovery"
    ) {
        return emit_usage_error(
            &format!(
                "Invalid --source '{source_filter}': expected all|stream|host|prelogin|crash|recovery."
            ),
            as_json,
        );
    }
    if !matches!(level_filter.as_str(), "all" | "warn" | "warning" | "error") {
        return emit_usage_error(
            &format!("Invalid --level '{level_filter}': expected all|warn|error."),
            as_json,
        );
    }
    let entries = build_logs_entries(
        &config,
        explicit_data_dir,
        &source_filter,
        &level_filter,
        max_lines,
    )
    .map_err(|err| anyhow::anyhow!(err))?;
    if as_json {
        cli_println!("{}", serde_json::to_string_pretty(&entries)?);
    } else if entries.is_empty() {
        cli_println!(
            "No matching Host log entries found (source={source_filter}, level={level_filter})."
        );
    } else {
        for item in &entries {
            let src = item.get("source").and_then(|v| v.as_str()).unwrap_or("log");
            let lvl = item.get("level").and_then(|v| v.as_str()).unwrap_or("info");
            let line = item.get("line").and_then(|v| v.as_str()).unwrap_or("");
            cli_println!("[{src}][{lvl}] {line}");
        }
    }
    Ok(0)
}

pub(super) fn cmd_upload_logs(args: &mut Vec<String>, as_json: bool, stdin_is_tty: bool, config: &HostConfig, explicit_data_dir: bool) -> Result<u8> {
    let dry_run = take_bool_flag(args, "--dry-run");
    let assume_yes = take_bool_flag(args, "--yes") || take_bool_flag(args, "-y");
    let correlate = extract_flag_value(args, "--correlate")?;
    let desc_long = extract_flag_value(args, "--description")?;
    let desc_short = extract_flag_value(args, "-d")?;
    if desc_long.is_some() && desc_short.is_some() {
        return emit_usage_error(
            "Specify either --description or -d, not both.",
            as_json,
        );
    }
    let description = desc_long.or(desc_short);
    if args.len() > 1 {
        return emit_usage_error(
            &format!(
                "Unexpected option '{}'. Usage: piulink-host upload-logs [--dry-run] [--yes|-y] [--correlate <receipt_id>] [--description <text>] [--json]",
                args[1]
            ),
            as_json,
        );
    }
    if let Some(ref corr) = correlate {
        let trimmed = corr.trim();
        let valid = !trimmed.is_empty()
            && trimmed.len() <= 64
            && trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
        if !valid {
            return emit_usage_error(
                "Invalid --correlate value: expected 1..=64 ASCII alphanumeric / '._-' characters.",
                as_json,
            );
        }
    }
    if let Some(ref desc) = description {
        if desc.chars().count() > 500 {
            return emit_usage_error(
                "Invalid --description: maximum length is 500 characters.",
                as_json,
            );
        }
    }

        let now_sec = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(1_700_000_000);
    let snapshot = HostDiagnosticsService::new(config.clone()).check();
    let log_events =
        collect_host_log_tail_events_for_config(config, explicit_data_dir, now_sec);
    let payload = build_host_diagnostics_upload_payload(
        now_sec,
        "windows-host",
        env!("CARGO_PKG_VERSION"),
        correlate.as_deref(),
        description.as_deref(),
        &snapshot,
        log_events,
    );
    let pretty_payload = serde_json::to_string_pretty(&payload)?;

    if dry_run {
        if as_json {
            cli_println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "dryRun": true,
                    "scope": "host-only",
                    "privacyGuarantee": "100% local dry-run with zero network traffic. User paths, IP addresses, URLs, and secrets are redacted.",
                    "endpoints": DEFAULT_DIAGNOSTICS_ENDPOINTS,
                    "payload": payload,
                }))?
            );
        } else {
            cli_println!("Local dry-run preview (zero network traffic):");
            cli_println!("{pretty_payload}");
        }
        return Ok(0);
    }

    if !assume_yes {
        if !stdin_is_tty {
            let msg = "User confirmation required before uploading diagnostic logs. Present the sanitized payload preview to the user, then re-run with `--yes` after explicit user approval.";
            if as_json {
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "uploaded": false,
                        "confirmationRequired": true,
                        "message": msg,
                        "payload": payload,
                    }))?
                );
            } else {
                eprintln!("--- Sanitized Host Diagnostic Payload Preview ---");
                eprintln!("{pretty_payload}");
                eprintln!("-------------------------------------------------");
                eprintln!("{msg}");
            }
            return Ok(2);
        }

        eprintln!("--- Sanitized Host Diagnostic Payload Preview ---");
        eprintln!("{pretty_payload}");
        eprintln!("-------------------------------------------------");
        eprint!(
            "Allow uploading this anonymized PiuLink Host diagnostic report? [y/N]: "
        );
        let _ = io::stderr().flush();
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            if as_json {
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "uploaded": false,
                        "cancelled": true,
                    }))?
                );
            } else {
                eprintln!("Diagnostic upload cancelled by user.");
            }
            return Ok(0);
        }
    }

    let compact_payload = serde_json::to_string(&payload)?;
    let receipt = upload_diagnostics_payload(&compact_payload)?;
    if as_json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "uploaded": true,
                "receipt": receipt,
                "platform": "windows-host",
                "correlate": correlate,
            }))?
        );
    } else {
        cli_println!("Uploaded PiuLink Host diagnostic report. Receipt ID: {receipt}");
    }
    Ok(0)
}
