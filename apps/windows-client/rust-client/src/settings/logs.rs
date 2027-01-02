use super::system::{self, valid_three_part};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, OnceLock,
    },
    time::{Duration, SystemTime},
};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

const LOG_LIMIT: u64 = 256 * 1024;
const SEGMENT_LIMIT: u64 = 4 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
const PRUNE_HIGH_WATER_BYTES: u64 = (MAX_TOTAL_BYTES * 4) / 5;
const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const CLEANUP_INTERVAL_SECS: u64 = 15 * 60;
const BREADCRUMB_CAP: usize = 128;
const MAX_RECENT_EVENTS: usize = 48;
const DIAGNOSTIC_EVENTS: &str = include_str!("../../../../../services/diagnostics/events.txt");
const ENDPOINT: &str = "https://piulink.atipiu.org:8443/piulink/v1/diagnostics";
const MIN_VALID_TIMESTAMP: i64 = 946_684_800;
const MAX_VALID_TIMESTAMP: i64 = 4_102_444_800;
const MAX_EVENTS: usize = 96;
const MAX_PAYLOAD_BYTES: usize = 32768;
const LEGACY_MAX_PAYLOAD_BYTES: usize = 16384;
const MAX_DETAIL_CHARS: usize = 240;

static LAST_CLEANUP_SECS: AtomicU64 = AtomicU64::new(0);
static BREADCRUMBS: OnceLock<Mutex<VecDeque<(i64, String, String)>>> = OnceLock::new();

fn push_breadcrumb(time: i64, code: &str, detail: &str) {
    let ring = BREADCRUMBS.get_or_init(|| Mutex::new(VecDeque::with_capacity(BREADCRUMB_CAP)));
    if let Ok(mut guard) = ring.lock() {
        if guard.len() >= BREADCRUMB_CAP {
            guard.pop_front();
        }
        let clipped: String = detail.trim().chars().take(256).collect();
        guard.push_back((time, code.to_owned(), clipped));
    }
}

fn valid_timestamp(time: i64) -> bool {
    (MIN_VALID_TIMESTAMP..=MAX_VALID_TIMESTAMP).contains(&time)
}

pub(super) fn directory() -> Result<PathBuf, String> {
    Ok(system::local_app_data()?
        .join("ATIPiu Labs")
        .join("PiuLink Client")
        .join("logs"))
}

pub(super) fn record(code: &str) {
    record_detail(code, "");
}

pub(super) fn record_detail(code: &str, detail: &str) {
    if !is_recordable_code(code) {
        return;
    }
    let _ = record_inner(code, detail);
}

fn is_recordable_code(code: &str) -> bool {
    if allowed_code(code) {
        return true;
    }
    if code.is_empty()
        || code.len() > 64
        || !code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return false;
    }
    code.starts_with("engine.")
        || code.starts_with("stream.")
        || code.starts_with("p2p.")
        || code.starts_with("pair.")
        || code.starts_with("connect.")
        || code.starts_with("host.")
        || code.starts_with("display.")
        || code.starts_with("crash.")
        || code.starts_with("player.")
        || code.starts_with("audio.")
        || code.starts_with("video.")
        || code.ends_with(".error")
        || code.ends_with("_error")
        || code.ends_with(".fail")
        || code.ends_with(".failed")
        || code.ends_with("_failed")
        || code.ends_with("_unhandled")
}

fn event_log_level(code: &str) -> &'static str {
    if code == "app.error"
        || code == "web.error"
        || code.starts_with("crash.")
        || code.ends_with(".error")
        || code.ends_with("_error")
        || code.ends_with(".fail")
        || code.ends_with(".failed")
        || code.ends_with("_failed")
        || code.ends_with("_unhandled")
    {
        "ERR"
    } else if code.ends_with(".warn") || code.ends_with(".warning") {
        "WARN"
    } else {
        "INFO"
    }
}

fn record_inner(code: &str, detail: &str) -> Result<(), String> {
    #[cfg(test)]
    {
        let _ = (code, detail);
        return Ok(());
    }
    #[cfg(not(test))]
    {
        let directory = directory()?;
        create_log_directory(&directory)?;
        let now = OffsetDateTime::now_utc();
        let stem = format!(
            "piulink-client-{:04}{:02}{:02}-rust",
            now.year(),
            u8::from(now.month()),
            now.day()
        );
        let timestamp = now.format(&Rfc3339).map_err(|_| "无法格式化日志时间。")?;
        let trimmed = detail.trim();
        let bounded_detail: String = trimmed.chars().take(1024).collect();
        push_breadcrumb(now.unix_timestamp(), code, &bounded_detail);
        let mut obj = serde_json::json!({
            "ts": timestamp,
            "level": event_log_level(code),
            "event": code,
            "module": "native-client"
        });
        if !bounded_detail.is_empty() {
            obj["detail"] = serde_json::Value::String(bounded_detail);
        }
        let row = obj.to_string() + "\r\n";
        let mut rotated = false;
        for segment in 0..32 {
            let path = directory.join(format!("{stem}-{segment:02}.jsonl"));
            if fs::symlink_metadata(&path).is_ok_and(|metadata| !plain(&metadata)) {
                continue;
            }
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                .open(&path)
                .map_err(io_error)?;
            let initial_len = file.metadata().map_err(io_error)?.len();
            if initial_len < SEGMENT_LIMIT {
                file.write_all(row.as_bytes()).map_err(io_error)?;
                rotated = segment > 0 && initial_len == 0;
                break;
            }
        }
        let now_secs = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let prev = LAST_CLEANUP_SECS.load(Ordering::Relaxed);
        if code == "app.start" || rotated || now_secs.saturating_sub(prev) >= CLEANUP_INTERVAL_SECS {
            LAST_CLEANUP_SECS.store(now_secs, Ordering::Relaxed);
            let _ = prune_directory(&directory, SystemTime::now(), RETENTION, MAX_TOTAL_BYTES);
        }
        Ok(())
    }
}

fn prune_directory(
    directory: &Path,
    now: SystemTime,
    retention: Duration,
    max_total_bytes: u64,
) -> Result<(), String> {
    let entries = files(directory)?;
    let mut kept = Vec::with_capacity(entries.len());
    let mut total = 0u64;
    // `files()` returns entries sorted newest-first.
    for (modified, size, path) in entries {
        if now.duration_since(modified).is_ok_and(|age| age > retention) {
            let _ = fs::remove_file(path);
            continue;
        }
        total = total.saturating_add(size);
        kept.push((size, path));
    }
    if total > max_total_bytes {
        let target = (max_total_bytes * 4) / 5;
        let _ = PRUNE_HIGH_WATER_BYTES;
        while total > target {
            let Some((size, path)) = kept.pop() else {
                break;
            };
            if fs::remove_file(path).is_ok() {
                total = total.saturating_sub(size);
            }
        }
    }
    Ok(())
}

pub(super) fn create_log_directory(path: &Path) -> Result<(), String> {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                return Err("日志路径包含 Windows 链接，无法安全访问。".into());
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    fs::create_dir_all(path).map_err(io_error)
}

fn plain(metadata: &fs::Metadata) -> bool {
    metadata.is_file() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}

fn files(directory: &Path) -> Result<Vec<(SystemTime, u64, PathBuf)>, String> {
    if !directory.exists() {
        return Ok(Vec::new());
    }
    create_log_directory(directory)?;
    let mut list: Vec<_> = fs::read_dir(directory)
        .map_err(io_error)?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_str().is_some_and(is_log_name))
        .filter_map(|entry| {
            let metadata = fs::symlink_metadata(entry.path()).ok()?;
            plain(&metadata).then_some((metadata.modified().ok()?, metadata.len(), entry.path()))
        })
        .collect();
    list.sort_by_key(|(modified, _, path)| (std::cmp::Reverse(*modified), path.clone()));
    Ok(list)
}

fn is_log_name(name: &str) -> bool {
    name.starts_with("piulink-client-") && name.ends_with(".jsonl")
}

pub(super) fn recent() -> Result<String, String> {
    let directory = directory()?;
    let mut limited = LOG_LIMIT;
    let mut sections = Vec::new();
    // `files()` returns newest files first; keep newest file and newest lines at the top
    // so the user immediately sees the latest events without scrolling past old logs.
    for (_, _, path) in files(&directory)? {
        if limited == 0 {
            break;
        }
        let (tail, consumed) = tail(&path, limited)?;
        limited = limited.saturating_sub(consumed);
        let heading = path.file_name().unwrap_or_default().to_string_lossy();
        let mut lines: Vec<&str> = tail
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        lines.reverse();
        if !lines.is_empty() {
            sections.push(format!("{heading}\r\n{}", lines.join("\r\n")));
        }
    }
    Ok(sections.join("\r\n\r\n"))
}

pub(super) fn clear() -> Result<(), String> {
    let mut first_err: Option<String> = None;
    for (_, _, path) in files(&directory()?)? {
        if let Err(err) = fs::remove_file(path) {
            if first_err.is_none() {
                first_err = Some(io_error(err));
            }
        }
    }
    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn tail(path: &Path, limit: u64) -> Result<(String, u64), String> {
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(path)
        .map_err(io_error)?;
    let size = file.metadata().map_err(io_error)?.len();
    let start = size.saturating_sub(limit);
    file.seek(SeekFrom::Start(start)).map_err(io_error)?;
    let mut content = Vec::new();
    file.take(limit)
        .read_to_end(&mut content)
        .map_err(io_error)?;
    let slice = if start > 0 {
        content
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(&[][..], |index| &content[index + 1..])
    } else {
        &content
    };
    Ok((
        String::from_utf8_lossy(slice).into_owned(),
        content.len() as u64,
    ))
}

fn allowed_code(code: &str) -> bool {
    DIAGNOSTIC_EVENTS.lines().any(|item| item == code)
}

#[derive(Debug, Serialize)]
struct Event {
    time: i64,
    code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    #[serde(rename = "elapsedMs", skip_serializing_if = "Option::is_none")]
    elapsed_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    build: Option<String>,
}

impl Event {
    fn basic(time: i64, code: String) -> Self {
        Self {
            time,
            code,
            level: None,
            reason: None,
            value: None,
            port: None,
            status: None,
            elapsed_ms: None,
            symbol: None,
            detail: None,
            build: None,
        }
    }
}

#[derive(Deserialize)]
struct LegacyLog<'a> {
    ts: &'a str,
    event: &'a str,
    #[serde(default)]
    level: Option<&'a str>,
    #[serde(default)]
    detail: Option<&'a str>,
}

fn normalize_level(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "debug" | "dbg" => Some("debug"),
        "info" | "inf" => Some("info"),
        "warn" | "warning" => Some("warning"),
        "err" | "error" | "fatal" | "severe" => Some("error"),
        _ => None,
    }
}

fn allows_reason_code(code: &str) -> bool {
    code.starts_with("connect.")
        || code.starts_with("stream.")
        || code.starts_with("pair.")
        || code.starts_with("p2p.")
        || code.starts_with("host.")
        || code.starts_with("engine.")
        || code.starts_with("display.")
        || matches!(
            code,
            "app.error" | "web.error" | "legacy.error" | "legacy.severe" | "legacy.warning" | "diag.snapshot"
        )
        || code.ends_with("_failed")
        || code.ends_with(".failed")
}

fn allows_symbol_code(code: &str) -> bool {
    matches!(
        code,
        "crash.frame"
            | "crash.exception"
            | "app.error"
            | "web.error"
            | "legacy.error"
            | "legacy.severe"
            | "legacy.warning"
            | "diag.snapshot"
    ) || code.starts_with("connect.")
        || code.starts_with("stream.")
        || code.starts_with("pair.")
        || code.starts_with("p2p.")
        || code.starts_with("host.")
        || code.starts_with("engine.")
        || code.starts_with("display.")
        || code.ends_with("_failed")
        || code.ends_with(".failed")
}

fn is_priority_event_fields(level: Option<&str>, code: &str) -> bool {
    matches!(level, Some("error" | "warning"))
        || code == "diag.snapshot"
        || code.starts_with("connect.")
        || code.starts_with("crash.")
        || code.starts_with("exit.")
        || code.ends_with(".error")
        || code.ends_with("_failed")
        || code.ends_with(".failed")
        || code.ends_with("_unhandled")
        || code == "legacy.severe"
        || code == "legacy.error"
}

fn is_priority_event(event: &Event) -> bool {
    is_priority_event_fields(event.level.as_deref(), &event.code)
}

fn is_priority_event_value(event: &serde_json::Value) -> bool {
    let level = event.get("level").and_then(|v| v.as_str());
    let code = event.get("code").and_then(|v| v.as_str()).unwrap_or("");
    is_priority_event_fields(level, code)
}

fn select_priority_window(mut events: Vec<Event>, max_len: usize) -> Vec<Event> {
    if events.len() <= max_len {
        return events;
    }
    while events.len() > max_len {
        if let Some(idx) = events.iter().position(|e| !is_priority_event(e)) {
            events.remove(idx);
        } else {
            events.remove(0);
        }
    }
    events
}

fn classify_reason(detail: &str) -> Option<String> {
    let lower = detail.to_ascii_lowercase();
    for (needle, reason) in [
        ("timeout", "timeout"),
        ("timed out", "timeout"),
        ("超时", "timeout"),
        ("rejected", "rejected"),
        ("401", "rejected"),
        ("403", "rejected"),
        ("拒绝", "rejected"),
        ("offline", "offline"),
        ("404", "offline"),
        ("离线", "offline"),
        ("unreachable", "unreachable"),
        ("不可达", "unreachable"),
        ("refused", "refused"),
        ("tls", "tls"),
        ("cert", "tls"),
        ("ssl", "tls"),
        ("证书", "tls"),
        ("dns", "dns"),
        ("codec", "codec"),
        ("d3d11", "codec"),
        ("decode", "codec"),
        ("nvdec", "codec"),
        ("display", "display"),
        ("monitor", "display"),
        ("audio", "audio"),
        ("service", "service"),
        ("503", "service"),
        ("暂不可用", "service"),
        ("not installed", "not_installed"),
        ("没有安装", "not_installed"),
        ("未安装", "not_installed"),
        ("nat", "nat"),
        ("ice", "nat"),
        ("stun", "nat"),
        ("proxy", "proxy"),
        ("permission", "permission"),
        ("denied", "permission"),
        ("cancel", "cancelled"),
        ("busy", "busy"),
        ("0xc000", "crash"),
        ("crash", "crash"),
        ("protocol", "protocol"),
        ("invalid", "invalid"),
        ("unknown", "unknown"),
    ] {
        if lower.contains(needle) {
            return Some(reason.to_owned());
        }
    }
    None
}

fn sanitize_event_detail(raw: &str) -> Option<String> {
    let scrubbed = sanitize_app_only_description(&raw.replace("\r\n", " ").replace(['\r', '\n', '\t'], " "));
    let collapsed = scrubbed.split_whitespace().collect::<Vec<_>>().join(" ");
    let clipped: String = collapsed
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_DETAIL_CHARS)
        .collect();
    let trimmed = clipped.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn extract_status(detail: &str) -> Option<u16> {
    for token in detail.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '=');
        if let Some(raw) = cleaned
            .strip_prefix("status=")
            .or_else(|| cleaned.strip_prefix("http="))
        {
            if let Ok(code) = raw.parse::<u16>() {
                if (100..=599).contains(&code) {
                    return Some(code);
                }
            }
        }
    }
    None
}

fn extract_elapsed_ms(detail: &str) -> Option<u32> {
    for token in detail.split_whitespace() {
        if let Some(raw) = token
            .strip_prefix("ms=")
            .or_else(|| token.strip_prefix("elapsedMs="))
            .or_else(|| token.strip_prefix("elapsed_ms="))
        {
            if let Ok(ms) = raw.trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<u32>() {
                if ms <= 86_400_000 {
                    return Some(ms);
                }
            }
        }
    }
    None
}

fn extract_symbol(detail: &str) -> Option<String> {
    for token in detail.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| matches!(c, ',' | ';' | ':' | '(' | ')'));
        if let Some(stage) = trimmed.strip_prefix("stage=") {
            if symbol(stage) {
                return Some(stage.to_owned());
            }
        }
    }
    for token in detail.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| matches!(c, ',' | ';' | ':' | '(' | ')'));
        if trimmed.starts_with("s_") && symbol(trimmed) {
            return Some(trimmed.to_owned());
        }
    }
    let lower = detail.to_ascii_lowercase();
    if lower.contains("player_exit:") {
        let code = detail
            .split("player_exit:")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().find(|t| t.chars().any(|c| c.is_ascii_digit())))
            .unwrap_or("err");
        let digits: String = code.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(16).collect();
        let sym = if digits.is_empty() {
            "player_exit".to_owned()
        } else {
            format!("player_exit_{digits}")
        };
        if symbol(&sym) {
            return Some(sym);
        }
    }
    None
}

fn project(line: &str) -> Option<Event> {
    let parsed: LegacyLog<'_> = serde_json::from_str(line.trim_start_matches('\u{feff}')).ok()?;
    let time = OffsetDateTime::parse(parsed.ts, &Rfc3339)
        .ok()?
        .unix_timestamp();
    if !valid_timestamp(time) {
        return None;
    }
    let code = if allowed_code(parsed.event) {
        parsed.event
    } else {
        "app.event"
    };
    let mut event = Event::basic(time, code.into());
    if let Some(lvl) = parsed.level.and_then(normalize_level) {
        event.level = Some(lvl.to_owned());
    }
    if let Some(detail) = parsed.detail.filter(|d| !d.trim().is_empty()) {
        if allows_reason_code(&event.code) {
            event.reason = classify_reason(detail);
        }
        event.elapsed_ms = extract_elapsed_ms(detail);
        event.status = extract_status(detail);
        if allows_symbol_code(&event.code) {
            event.symbol = extract_symbol(detail);
        }
        event.detail = sanitize_event_detail(detail);
    }
    Some(event)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedEvent {
    time: i64,
    code: String,
    reason: Option<String>,
    value: Option<i32>,
    port: Option<u16>,
    status: Option<u16>,
    elapsed_ms: Option<u32>,
    symbol: Option<String>,
    build: Option<String>,
}

fn existing_events(path: &Path, limit: u64) -> Vec<SavedEvent> {
    if !fs::symlink_metadata(path).is_ok_and(|metadata| plain(&metadata) && metadata.len() <= limit)
    {
        return Vec::new();
    }
    let mut data = Vec::new();
    if File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut data))
        .is_err()
        || data.len() as u64 > limit
    {
        return Vec::new();
    }
    serde_json::from_slice(&data).unwrap_or_default()
}

fn collect() -> Result<Vec<Event>, String> {
    let directory = directory()?;
    let mut all_recent: Vec<Event> = Vec::new();
    let files = files(&directory)?;
    for (_, _, path) in files.into_iter().take(4).rev() {
        for line in tail(&path, 65536)?.0.lines() {
            if let Some(event) = project(line) {
                if let Some(prev) = all_recent.last_mut() {
                    if prev.code == event.code
                        && prev.level == event.level
                        && prev.reason == event.reason
                        && prev.symbol == event.symbol
                        && prev.detail == event.detail
                    {
                        prev.time = event.time;
                        prev.value = Some(prev.value.unwrap_or(1).saturating_add(1));
                        continue;
                    }
                }
                all_recent.push(event);
            }
        }
    }
    let total_scanned = all_recent.len();
    let error_scanned = all_recent.iter().filter(|e| is_priority_event(e)).count();
    let last_error_hint = all_recent
        .iter()
        .rev()
        .find(|e| is_priority_event(e))
        .map(|e| {
            let mut s = e.code.clone();
            if let Some(r) = &e.reason {
                s.push_str(" reason=");
                s.push_str(r);
            }
            if let Some(d) = &e.detail {
                s.push_str(" ");
                s.push_str(&d.chars().take(120).collect::<String>());
            }
            s
        })
        .unwrap_or_else(|| "none".into());
    let mut events = select_priority_window(all_recent, MAX_RECENT_EVENTS);
    let now_ts = OffsetDateTime::now_utc().unix_timestamp();
    if valid_timestamp(now_ts) {
        let mut snap = Event::basic(now_ts, "diag.snapshot".into());
        snap.level = Some("info".into());
        snap.detail = sanitize_event_detail(&format!(
            "scanned={total_scanned} priority={error_scanned} last_err=({last_error_hint})"
        ));
        events.push(snap);
    }
    let connections = existing_events(&directory.join("diagnostic-connections.json"), 4096);
    let limit = connections.len().saturating_sub(8);
    for item in connections.into_iter().skip(limit) {
        let Some(reason) = item.reason.filter(|reason| {
            matches!(
                reason.as_str(),
                "timeout"
                    | "tls"
                    | "dns"
                    | "refused"
                    | "offline"
                    | "unreachable"
                    | "unknown"
                    | "invalid"
                    | "protocol"
                    | "rejected"
                    | "cancelled"
                    | "permission"
                    | "busy"
                    | "unsupported"
                    | "codec"
                    | "display"
                    | "audio"
                    | "service"
                    | "nat"
                    | "proxy"
                    | "crash"
                    | "not_installed"
            )
        }) else {
            continue;
        };
        if !valid_timestamp(item.time)
            || !item.code.starts_with("connect.")
            || !allowed_code(&item.code)
        {
            continue;
        }
        let mut event = Event::basic(item.time, item.code);
        event.reason = Some(reason);
        event.value = item.value;
        event.port = item.port.filter(|&port| port > 0);
        event.status = item.status.filter(|status| (100..=599).contains(status));
        event.elapsed_ms = item.elapsed_ms.filter(|&value| value <= 86400000);
        events.push(event);
    }
    for item in existing_events(&directory.join("diagnostic-crash.json"), 24000)
        .into_iter()
        .take(40)
    {
        if !valid_timestamp(item.time)
            || !matches!(item.code.as_str(), "crash.exception" | "crash.frame")
            || item.symbol.as_ref().is_some_and(|text| !symbol(text))
            || item
                .build
                .as_ref()
                .is_some_and(|text| !valid_three_part(text))
        {
            continue;
        }
        let mut event = Event::basic(item.time, item.code);
        event.symbol = item.symbol;
        event.build = item.build;
        event.value = item.value.filter(|&v| (0..=1_000_000).contains(&v));
        events.push(event);
    }
    Ok(events)
}

fn symbol(text: &str) -> bool {
    let mut bytes = text.bytes();
    (1..=159).contains(&text.len())
        && bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || b"_$".contains(&byte))
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || b"_.$".contains(&byte))
}

const REDACTED_SECRET_KEYS_NORM: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "passcode",
    "currentpassword",
    "temppassword",
    "secret",
    "secretkey",
    "clientsecret",
    "privatekey",
    "publickey",
    "servercert",
    "clientcert",
    "cert",
    "certificate",
    "transportkey",
    "token",
    "accesstoken",
    "refreshtoken",
    "sessiontoken",
    "authtoken",
    "idtoken",
    "xpiulinktoken",
    "cookie",
    "setcookie",
    "session",
    "sessionid",
    "sessionkey",
    "permit",
    "pin",
    "pairingpin",
    "auth",
    "authorization",
    "xmeshauth",
    "bearer",
    "invite",
    "invitecode",
    "apikey",
    "ticket",
    "leaseid",
    "proof",
    "credential",
    "hmac",
    "signature",
    "jwt",
];

fn is_normalized_secret_key(raw_key: &str) -> bool {
    // Strip non-ASCII prefix (e.g. CJK in `票据ticket`) and surrounding quotes/brackets,
    // keeping only trailing ASCII identifier characters.
    let trimmed = raw_key.trim_matches(|c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | '(' | '[' | '{' | ',' | ';')
    });
    let tail_start = trimmed
        .char_indices()
        .rev()
        .take_while(|&(_, ch)| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        .last()
        .map(|(idx, _)| idx)
        .unwrap_or(trimmed.len());
    let candidate = &trimmed[tail_start..];
    if candidate.is_empty() {
        return false;
    }
    let norm: String = candidate
        .bytes()
        .filter(|b| b.is_ascii_alphanumeric())
        .map(|b| (b as char).to_ascii_lowercase())
        .collect();
    REDACTED_SECRET_KEYS_NORM.contains(&norm.as_str())
}

fn scrub_pem_blocks(input: &str) -> String {
    let mut s = input.to_owned();
    loop {
        let lower = s.to_ascii_lowercase();
        let Some(begin) = lower.find("-----begin ") else {
            break;
        };
        let end_span = if let Some(rel_end) = lower[begin..].find("-----end ") {
            let after_end = begin + rel_end + "-----end ".len();
            if let Some(close_dashes) = lower[after_end..].find("-----") {
                after_end + close_dashes + 5
            } else {
                s.len()
            }
        } else {
            s[begin..]
                .find('\n')
                .map(|nl| begin + nl)
                .unwrap_or(s.len())
        };
        s.replace_range(begin..end_span, "[redacted]");
    }
    s
}

fn scrub_inline_spans(line: &str) -> String {
    let mut s = scrub_quoted_and_spaced_user_paths(line);
    s = scrub_inline_urls_and_fragments(&s);
    s = scrub_inline_json_secrets(&s);
    s = scrub_inline_auth_schemes(&s);
    s = scrub_inline_kv_secrets(&s);
    s = scrub_inline_ips(&s);
    s
}

fn scrub_quoted_and_spaced_user_paths(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Quoted Windows user path: "C:\Users\John Doe\my file.txt"
        if matches!(bytes[i], b'"' | b'\'') && i + 10 < bytes.len() {
            let q = bytes[i];
            let inner = &line[i + 1..];
            if starts_with_win_user_root(inner) || starts_with_unix_user_root(inner) {
                if let Some(end_q) = inner.find(q as char) {
                    out.push(q as char);
                    out.push_str("[path]");
                    out.push(q as char);
                    i += 1 + end_q + 1;
                    continue;
                }
            }
        }
        let rest = &line[i..];
        if let Some(span_len) = match_unquoted_user_path_len(rest) {
            out.push_str("[path]");
            i += span_len;
            continue;
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn starts_with_win_user_root(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 9 || !b[0].is_ascii_alphabetic() || b[1] != b':' || !matches!(b[2], b'\\' | b'/') {
        return false;
    }
    let tail = s[3..].to_ascii_lowercase();
    tail.starts_with("users\\")
        || tail.starts_with("users/")
        || tail.starts_with("documents and settings\\")
        || tail.starts_with("documents and settings/")
}

fn starts_with_unix_user_root(s: &str) -> bool {
    [
        "/Users/",
        "/home/",
        "/root/",
        "/data/user/",
        "/storage/emulated/",
        "/var/mobile/",
        "/private/var/",
    ]
    .iter()
    .any(|p| s.starts_with(p))
}

fn match_unquoted_user_path_len(s: &str) -> Option<usize> {
    let root_len = if starts_with_win_user_root(s) {
        let lower = s[3..].to_ascii_lowercase();
        if lower.starts_with("users") {
            3 + "users".len() + 1
        } else {
            3 + "documents and settings".len() + 1
        }
    } else if let Some(prefix) = [
        "/Users/",
        "/home/",
        "/root/",
        "/data/user/",
        "/storage/emulated/",
        "/var/mobile/",
        "/private/var/",
    ]
    .into_iter()
    .find(|p| s.starts_with(p))
    {
        prefix.len()
    } else if s.starts_with(r"\\") && s.len() > 3 && !s.as_bytes()[2].is_ascii_whitespace() {
        2
    } else {
        return None;
    };

    // Consume segments. Intermediate directory segments (followed by `\` or `/`) may contain
    // up to 3 single spaces (e.g. `John Doe\Desktop\id_rsa`), provided no `:` or quote appears.
    let bytes = s.as_bytes();
    let mut cursor = root_len;
    loop {
        let seg_start = cursor;
        let mut spaces = 0usize;
        let mut i = cursor;
        let mut next_slash = None;
        while i < bytes.len() {
            let b = bytes[i];
            if matches!(b, b'\\' | b'/') {
                if i > seg_start && bytes[i - 1] != b' ' {
                    next_slash = Some(i);
                }
                break;
            }
            if matches!(b, b'"' | b'\'' | b'<' | b'>' | b':' | b'\t' | b'\r' | b'\n') {
                break;
            }
            if b == b' ' {
                // Only allow single spaces followed by a non-slash character.
                if i == seg_start
                    || spaces >= 3
                    || i + 1 >= bytes.len()
                    || matches!(bytes[i + 1], b' ' | b'\\' | b'/' | b'"' | b'\'')
                {
                    break;
                }
                spaces += 1;
            }
            i += 1;
        }
        if let Some(slash_pos) = next_slash {
            cursor = slash_pos + 1;
            continue;
        }
        break;
    }
    // Final path leaf stops at whitespace or quotes/delimiters.
    while cursor < bytes.len() {
        let ch = s[cursor..].chars().next().unwrap();
        if ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | ',' | ';' | ')') {
            break;
        }
        cursor += ch.len_utf8();
    }
    (cursor > root_len).then_some(cursor)
}

fn scrub_inline_urls_and_fragments(line: &str) -> String {
    let mut s = line.to_owned();
    let schemes = ["https://", "http://", "piulink://", "rtsp://", "wss://", "ws://"];
    let mut from = 0usize;
    while from < s.len() {
        if !s.is_char_boundary(from) {
            break;
        }
        let lower = s[from..].to_ascii_lowercase();
        let found = schemes
            .iter()
            .filter_map(|sc| lower.find(sc).map(|pos| from + pos))
            .min();
        let Some(start) = found else {
            break;
        };
        let mut end = start;
        for (off, ch) in s[start..].char_indices() {
            if !ch.is_ascii()
                || ch.is_ascii_whitespace()
                || ch.is_ascii_control()
                || matches!(ch, '"' | '\'' | '<' | '>')
            {
                break;
            }
            end = start + off + ch.len_utf8();
        }
        // Trim trailing sentence punctuation unless part of URL fragment/path.
        while end > start && matches!(s.as_bytes()[end - 1], b',' | b';' | b')' | b']' | b'}') {
            end -= 1;
        }
        s.replace_range(start..end, "[url]");
        from = start + "[url]".len();
    }

    // Also scrub standalone invite fragments like `#room.host.key.secret.extra` or `/join#secret`.
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let tail = &s[i + 1..];
            let tok_len = tail
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'-' | b'.'))
                .count();
            let tok = &tail[..tok_len];
            let dot_parts: Vec<&str> = tok.split('.').collect();
            let is_dotted_invite =
                dot_parts.len() >= 3 && dot_parts.iter().all(|p| p.len() >= 4);
            let is_long_secret = tok.len() >= 12 && !tok.starts_with('[');
            if is_dotted_invite || is_long_secret {
                out.push_str("#[redacted]");
                i += 1 + tok_len;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn scrub_inline_json_secrets(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            if let Some(key_end_rel) = line[i + 1..].find('"') {
                let key = &line[i + 1..i + 1 + key_end_rel];
                if is_normalized_secret_key(key) {
                    let mut cur = i + 1 + key_end_rel + 1;
                    while cur < bytes.len() && bytes[cur].is_ascii_whitespace() {
                        cur += 1;
                    }
                    if cur < bytes.len() && bytes[cur] == b':' {
                        cur += 1;
                        while cur < bytes.len() && bytes[cur].is_ascii_whitespace() {
                            cur += 1;
                        }
                        if cur < bytes.len() && bytes[cur] == b'"' {
                            let val_start = cur + 1;
                            let mut val_end = val_start;
                            while val_end < bytes.len() && bytes[val_end] != b'"' {
                                if bytes[val_end] == b'\\' && val_end + 1 < bytes.len() {
                                    val_end += 2;
                                } else {
                                    val_end += 1;
                                }
                            }
                            if val_end < bytes.len() && bytes[val_end] == b'"' {
                                out.push('"');
                                out.push_str(key);
                                out.push_str("\": \"[redacted]\"");
                                i = val_end + 1;
                                continue;
                            }
                        }
                    }
                }
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn scrub_inline_auth_schemes(line: &str) -> String {
    let mut s = line.to_owned();
    for scheme in ["bearer ", "basic "] {
        let mut from = 0usize;
        while from < s.len() {
            if !s.is_char_boundary(from) {
                break;
            }
            let lower = s[from..].to_ascii_lowercase();
            let Some(rel) = lower.find(scheme) else {
                break;
            };
            let pos = from + rel;
            if pos > 0 && s.as_bytes()[pos - 1].is_ascii_alphanumeric() {
                from = pos + scheme.len();
                continue;
            }
            let mut val_start = pos + scheme.len();
            while val_start < s.len() && s.as_bytes()[val_start] == b' ' {
                val_start += 1;
            }
            let tok_len = s[val_start..]
                .bytes()
                .take_while(|b| {
                    b.is_ascii_alphanumeric()
                        || matches!(*b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
                })
                .count();
            if tok_len >= 8 {
                s.replace_range(val_start..val_start + tok_len, "[redacted]");
                from = val_start + "[redacted]".len();
            } else {
                from = val_start;
            }
        }
    }
    s
}

fn scrub_inline_kv_secrets(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() {
            let prev_is_ident = i > 0
                && (bytes[i - 1].is_ascii_alphanumeric()
                    || bytes[i - 1] == b'_'
                    || bytes[i - 1] == b'-');
            if !prev_is_ident {
                let key_start = i;
                let mut key_end = i;
                while key_end < bytes.len()
                    && (bytes[key_end].is_ascii_alphanumeric()
                        || bytes[key_end] == b'_'
                        || bytes[key_end] == b'-')
                {
                    key_end += 1;
                }
                let key = &line[key_start..key_end];
                if is_normalized_secret_key(key) {
                    let mut sep_pos = key_end;
                    while sep_pos < bytes.len() && bytes[sep_pos] == b' ' {
                        sep_pos += 1;
                    }
                    if sep_pos < bytes.len() && matches!(bytes[sep_pos], b'=' | b':') {
                        let after_sep = sep_pos + 1;
                        // Only handle inline value on the same token here; trailing `key:` / `key=`
                        // followed by space or newline is handled by `clean_redacted_line`'s `redact_next`.
                        if after_sep < bytes.len() && !bytes[after_sep].is_ascii_whitespace() {
                            let mut val_end = after_sep;
                            if matches!(bytes[val_end], b'"' | b'\'') {
                                let q = bytes[val_end];
                                val_end += 1;
                                while val_end < bytes.len() && bytes[val_end] != q {
                                    val_end += 1;
                                }
                                if val_end < bytes.len() {
                                    val_end += 1;
                                }
                            } else {
                                while val_end < bytes.len() {
                                    let ch = line[val_end..].chars().next().unwrap();
                                    if ch.is_whitespace()
                                        || matches!(
                                            ch,
                                            ',' | ';' | '"' | '\'' | '&' | ')' | ']' | '}'
                                        )
                                    {
                                        break;
                                    }
                                    val_end += ch.len_utf8();
                                }
                            }
                            let val = &line[after_sep..val_end];
                            if val != "[redacted]" && val != "\"[redacted]\"" {
                                out.push_str("[redacted]");
                                i = val_end;
                                continue;
                            }
                        }
                    }
                }
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn has_local_version_context(prefix: &str) -> bool {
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

fn match_ipv4_at(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut cursor = 0usize;
    for octet_idx in 0..4 {
        let start = cursor;
        while cursor < bytes.len() && bytes[cursor].is_ascii_digit() && cursor - start < 4 {
            cursor += 1;
        }
        if cursor == start || cursor - start > 3 {
            return None;
        }
        let val: u16 = s[start..cursor].parse().ok()?;
        if val > 255 {
            return None;
        }
        if octet_idx < 3 {
            if cursor >= bytes.len() || bytes[cursor] != b'.' {
                return None;
            }
            cursor += 1;
        }
    }
    // Must not be followed immediately by another dot or ASCII alphanumeric.
    if cursor < bytes.len() && (bytes[cursor] == b'.' || bytes[cursor].is_ascii_alphanumeric()) {
        return None;
    }
    // Optional `:port`
    if cursor < bytes.len() && bytes[cursor] == b':' {
        let p_start = cursor + 1;
        let mut p_end = p_start;
        while p_end < bytes.len() && bytes[p_end].is_ascii_digit() && p_end - p_start <= 5 {
            p_end += 1;
        }
        if p_end > p_start && (p_end - p_start) <= 5 {
            if let Ok(port) = s[p_start..p_end].parse::<u32>() {
                if port <= 65535
                    && (p_end == bytes.len() || !bytes[p_end].is_ascii_alphanumeric())
                {
                    cursor = p_end;
                }
            }
        }
    }
    Some(cursor)
}

fn match_ipv6_at(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.first() == Some(&b'[') {
        let close = s[1..].find(']')? + 1;
        let inner = &s[1..close];
        let addr_part = inner.split('%').next().unwrap_or(inner);
        if addr_part.bytes().filter(|&b| b == b':').count() >= 2
            && addr_part
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            let mut end = close + 1;
            if end < bytes.len() && bytes[end] == b':' {
                let p_start = end + 1;
                let mut p_end = p_start;
                while p_end < bytes.len() && bytes[p_end].is_ascii_digit() && p_end - p_start <= 5 {
                    p_end += 1;
                }
                if p_end > p_start && (p_end - p_start) <= 5 {
                    end = p_end;
                }
            }
            return Some(end);
        }
        return None;
    }
    let mut end = 0usize;
    let mut colons = 0usize;
    while end < bytes.len() && (bytes[end].is_ascii_hexdigit() || bytes[end] == b':') {
        if bytes[end] == b':' {
            colons += 1;
        }
        end += 1;
    }
    if colons < 2 || end < 3 {
        return None;
    }
    let candidate = &s[..end];
    let check_part = candidate.trim_end_matches(':');
    let candidate_len = if candidate.ends_with("::") || !candidate.ends_with(':') {
        end
    } else {
        check_part.len()
    };
    let addr_str = &s[..candidate_len];
    if addr_str.parse::<std::net::Ipv6Addr>().is_err() {
        return None;
    }
    let mut total_end = candidate_len;
    if total_end < bytes.len() && bytes[total_end] == b'%' {
        let mut z = total_end + 1;
        while z < bytes.len()
            && (bytes[z].is_ascii_alphanumeric() || matches!(bytes[z], b'.' | b'_' | b'-'))
        {
            z += 1;
        }
        if z > total_end + 1 {
            total_end = z;
        }
    }
    Some(total_end)
}

fn scrub_inline_ips(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let prev_blocks_ip = i > 0
            && (bytes[i - 1].is_ascii_alphanumeric()
                || bytes[i - 1] == b'.'
                || (bytes[i - 1] == b':' && bytes[i] != b':' && bytes[i] != b'['));
        if !prev_blocks_ip {
            if let Some(v6_len) = match_ipv6_at(&line[i..]) {
                out.push_str("[ip]");
                i += v6_len;
                continue;
            }
            if bytes[i].is_ascii_digit() {
                if let Some(v4_len) = match_ipv4_at(&line[i..]) {
                    if !has_local_version_context(&line[..i]) {
                        out.push_str("[ip]");
                        i += v4_len;
                        continue;
                    }
                }
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn clean_redacted_line(text: &str, redact_next: &mut bool) -> String {
    let pre_scrubbed = scrub_inline_spans(text);
    let mut out = String::with_capacity(pre_scrubbed.len());
    for (idx, word) in pre_scrubbed.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let lower = word.to_ascii_lowercase();
        let redacted = if *redact_next {
            *redact_next = false;
            Some("[redacted]")
        } else if lower.starts_with("piulink://")
            || lower.starts_with("http://")
            || lower.starts_with("https://")
        {
            Some("[url]")
        } else if is_user_path(word, &lower) {
            Some("[path]")
        } else if is_secret_kv(&lower) {
            *redact_next = lower.ends_with(['=', ':']);
            Some("[redacted]")
        } else if is_ip_token(word) {
            Some("[ip]")
        } else {
            None
        };
        if let Some(tag) = redacted {
            out.push_str(tag);
        } else {
            out.push_str(word);
        }
    }
    out
}

fn is_user_path(word: &str, lower: &str) -> bool {
    let win_user = lower.len() > 10
        && lower.as_bytes()[0].is_ascii_alphabetic()
        && lower.as_bytes()[1] == b':'
        && (lower[2..].starts_with(r"\users\") || lower[2..].starts_with("/users/"));
    let unix_user = lower.starts_with("/users/") || lower.starts_with("/home/");
    win_user || unix_user || word.starts_with(r"\\")
}

fn is_secret_kv(lower: &str) -> bool {
    let Some((k, v)) = lower.split_once(['=', ':']) else {
        return false;
    };
    if v.trim() == "\"[redacted]\"" || v.trim() == "[redacted]" {
        return false;
    }
    is_normalized_secret_key(k)
}

fn is_ip_token(word: &str) -> bool {
    let trimmed = word.trim_matches(|c: char| matches!(c, '(' | ')' | ',' | ';' | '"' | '\''));
    if trimmed.is_empty() {
        return false;
    }
    if let Some(inner) = trimmed.strip_prefix('[') {
        if let Some((addr, _)) = inner.split_once(']') {
            return addr.contains(':');
        }
    }
    let host = trimmed.split(':').next().unwrap_or(trimmed);
    let octets: Vec<&str> = host.split('.').collect();
    if octets.len() == 4
        && octets
            .iter()
            .all(|part| !part.is_empty() && part.len() <= 3 && part.bytes().all(|b| b.is_ascii_digit()))
    {
        return true;
    }
    trimmed.bytes().filter(|&b| b == b':').count() >= 2
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'.' | b'%'))
}

pub(super) fn sanitize_app_only_description(input: &str) -> String {
    let without_pem = scrub_pem_blocks(input);
    let mut redact_next = false;
    without_pem
        .lines()
        .map(|line| clean_redacted_line(line, &mut redact_next))
        .collect::<Vec<_>>()
        .join("\n")
}

fn description(input: &str) -> Result<Option<String>, String> {
    let cleaned = sanitize_app_only_description(&input.replace("\r\n", "\n").replace('\r', "\n"));
    let trimmed = cleaned.trim();
    if trimmed.encode_utf16().count() > 500
        || trimmed
            .chars()
            .any(|value| value.is_control() && !matches!(value, '\n' | '\t'))
    {
        return Err("请将问题描述控制在 500 字以内，并删除不可显示的字符。".into());
    }
    Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
}

pub(super) fn device_summary() -> String {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(0);
    let (w, h) = unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN,
        };
        (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN))
    };
    let summary = format!(
        "[env: Windows {} | {}C | {}x{}]",
        std::env::consts::ARCH,
        cores,
        w,
        h
    );
    summary.chars().filter(|c| !c.is_control()).take(120).collect()
}

fn attach_device_summary(user: Option<String>) -> String {
    let env = device_summary();
    let Some(text) = user.filter(|value| !value.is_empty()) else {
        return env;
    };
    let env_units = env.encode_utf16().count() + 1;
    let budget = 500usize.saturating_sub(env_units);
    if budget == 0 {
        return env;
    }
    let mut kept = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let len = ch.len_utf16();
        if used + len > budget {
            break;
        }
        kept.push(ch);
        used += len;
    }
    format!("{kept}\n{env}")
}

pub(super) fn recent_events_json() -> Vec<serde_json::Value> {
    collect()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| serde_json::to_value(item).ok())
        .collect()
}

pub(super) fn build_report_value(version: &str, input: &str) -> Result<serde_json::Value, String> {
    let described = attach_device_summary(description(input)?);
    if !valid_three_part(version) {
        return Err("无法读取用于诊断的安装版本。".into());
    }
    let mut events = collect()?;
    if events.is_empty() {
        return Err("没有可上传的诊断记录。".into());
    }
    events = select_priority_window(events, MAX_EVENTS);
    loop {
        let payload = serde_json::json!({
            "schema": 1, "platform": "windows-client", "version": version, "description": described, "events": events,
        });
        let size = serde_json::to_vec(&payload)
            .map_err(|_| "无法生成诊断摘要。")?
            .len();
        if size <= MAX_PAYLOAD_BYTES || events.len() <= 1 {
            return Ok(payload);
        }
        if let Some(idx) = events.iter().position(|e| !is_priority_event(e)) {
            events.remove(idx);
        } else {
            events.remove(0);
        }
    }
}

pub(super) fn preview_json(version: &str, input: &str) -> Result<String, String> {
    let payload = build_report_value(version, input)?;
    serde_json::to_string_pretty(&payload).map_err(|_| "无法生成诊断摘要。".into())
}

pub(super) fn upload(version: &str, input: &str) -> Result<String, String> {
    let payload = build_report_value(version, input)?;
    upload_value(&payload, ENDPOINT)
}

pub(super) fn upload_preview(preview: &str) -> Result<String, String> {
    let payload: serde_json::Value = serde_json::from_str(preview).map_err(|_| "诊断预览已失效，请重新预览。")?;
    upload_value(&payload, ENDPOINT)
}

fn build_upload_agent(direct: bool) -> ureq::Agent {
    let mut builder = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(18)));
    if direct {
        builder = builder.proxy(None);
    }
    builder.build().into()
}

fn legacy_compatible_payload(payload: &serde_json::Value) -> Result<Vec<u8>, String> {
    let mut legacy = payload.clone();
    let mut events = legacy
        .get_mut("events")
        .and_then(|v| v.as_array_mut())
        .map(std::mem::take);
    if let Some(ref mut list) = events {
        for ev in list.iter_mut() {
            if let Some(obj) = ev.as_object_mut() {
                obj.remove("detail");
            }
        }
    }
    loop {
        if let Some(list) = events.as_ref() {
            if let Some(slot) = legacy.get_mut("events") {
                *slot = serde_json::Value::Array(list.clone());
            }
        }
        let bytes = serde_json::to_vec(&legacy).map_err(|_| "无法生成诊断摘要。")?;
        if bytes.len() <= LEGACY_MAX_PAYLOAD_BYTES {
            return Ok(bytes);
        }
        let Some(ref mut list) = events else {
            return Err("摘要超出上传大小限制。".into());
        };
        if list.len() <= 1 {
            return Err("摘要超出上传大小限制。".into());
        }
        if let Some(idx) = list.iter().position(|e| !is_priority_event_value(e)) {
            list.remove(idx);
        } else {
            list.remove(0);
        }
    }
}

fn send_payload(
    data: &[u8],
    endpoint: &str,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    // Prefer direct connection to the Alibaba Cloud IP endpoint (bypassing stale local proxies),
    // and fall back to environment proxy if direct access fails.
    let mut errors = Vec::new();
    let mut response = None;
    for direct in [true, false] {
        let http = build_upload_agent(direct);
        match http
            .post(endpoint)
            .header("Content-Type", "application/json")
            .send(data)
        {
            Ok(resp) if direct && matches!(resp.status().as_u16(), 502 | 503 | 504) => {
                response = Some(resp);
                continue;
            }
            Ok(resp) => return Ok(resp),
            Err(err) => {
                let label = if direct { "direct" } else { "proxy" };
                errors.push(format!("{label}: {err}"));
            }
        }
    }
    match response {
        Some(resp) => Ok(resp),
        None => Err(format!("无法连接诊断服务器（{}）。", errors.join("; "))),
    }
}

fn upload_value(payload: &serde_json::Value, endpoint: &str) -> Result<String, String> {
    let data = serde_json::to_vec(payload).map_err(|_| "无法生成诊断摘要。")?;
    if data.len() > MAX_PAYLOAD_BYTES {
        return Err("摘要超出上传大小限制。".into());
    }
    let mut response = send_payload(data.as_slice(), endpoint)?;
    let status = response.status().as_u16();
    if status == 400 || (status == 413 && data.len() > LEGACY_MAX_PAYLOAD_BYTES) {
        let legacy_data = legacy_compatible_payload(payload)?;
        response = send_payload(legacy_data.as_slice(), endpoint)?;
    }
    match response.status().as_u16() {
        429 => return Err("提交过于频繁，请稍后重试。".into()),
        201 => {}
        400 => {
            let mut body = String::new();
            let _ = response
                .body_mut()
                .as_reader()
                .take(256)
                .read_to_string(&mut body);
            let detail = body.trim().replace(['\r', '\n'], " ");
            if detail.is_empty() {
                return Err("诊断服务器返回 HTTP 400，请稍后重试。".into());
            }
            return Err(format!("诊断服务器返回 HTTP 400（{detail}），请稍后重试。"));
        }
        status => return Err(format!("诊断服务器返回 HTTP {status}，请稍后重试。")),
    }
    let mut receipt = String::new();
    response
        .body_mut()
        .as_reader()
        .take(21)
        .read_to_string(&mut receipt)
        .map_err(io_error)?;
    if receipt.len() != 20
        || !receipt
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("服务器回执无效。".into());
    }
    Ok(receipt)
}

fn io_error(error: io::Error) -> String {
    format!("无法读写诊断文件（{error}）。")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmed_report_is_the_payload_on_the_wire() {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}", server.local_addr().unwrap());
        let approved = serde_json::json!({"description":"reviewed", "events":[{"code":"app.event"}]});
        let expected = approved.clone();
        let fixture = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut length = None;
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" { break; }
                if let Some((name, value)) = line.split_once(':') {
                    if name.eq_ignore_ascii_case("Content-Length") { length = value.trim().parse::<usize>().ok(); }
                }
            }
            let mut bytes = vec![0; length.unwrap()];
            reader.read_exact(&mut bytes).unwrap();
            assert_eq!(serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(), expected);
            stream.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 20\r\n\r\n00112233445566778899").unwrap();
        });
        assert_eq!(upload_value(&approved, &endpoint).unwrap(), "00112233445566778899");
        fixture.join().unwrap();
    }

    #[test]
    fn diagnostic_projection_does_not_copy_private_log_fields() {
        let event = project(r#"{"ts":"2026-11-20T14:22:41.9040000+08:00","event":"connect.auth","message":"private data","fields":{"ip":"192.0.2.12"}}"#).unwrap();
        assert_eq!(event.code, "connect.auth");
        let message = serde_json::to_string(&event).unwrap();
        assert!(!message.contains("message"));
        assert!(!message.contains("192.0"));
    }

    #[test]
    fn upload_description_preserves_text_and_bounds_windows_characters() {
        assert_eq!(description("  A\r\nB  ").unwrap().as_deref(), Some("A\nB"));
        assert!(description(&"🧪".repeat(251)).is_err());
        assert!(description("a\u{7}").is_err());
        assert!(valid_three_part("0.2.236"));
        assert!(!valid_three_part("0.2.236-alpha"));
    }

    #[test]
    fn sanitize_app_only_description_redacts_ips_urls_paths_and_secrets() {
        let raw = r"connect failed 192.168.1.40:48989 via piulink://join#secret and C:\Users\Alice\test.txt token=abc123 [fe80::1]:48989";
        let sanitized = sanitize_app_only_description(raw);
        assert!(!sanitized.contains("192.168.1.40"));
        assert!(!sanitized.contains("piulink://"));
        assert!(!sanitized.contains("Alice"));
        assert!(!sanitized.contains("abc123"));
        assert_eq!(sanitize_app_only_description("password: example token=\nexample2"), "[redacted] [redacted] [redacted]\n[redacted]");
        assert!(!sanitized.contains("fe80::1"));
        assert!(sanitized.contains("[ip]"));
        assert!(sanitized.contains("[url]"));
        assert!(sanitized.contains("[path]"));
        assert!(sanitized.contains("[redacted]"));
    }

    #[test]
    fn sanitize_app_only_description_redacts_cjk_adjacent_urls_ipv6_spaced_paths_and_protocol_secrets() {
        let raw = concat!(
            "邀请链接https://piulink.atipiu.org:8443/piulink/join#FAKE_INVITE_TOKEN_999 ",
            "五段片段#r111.h222.k333.s444.e555 ",
            "公网地址203.0.113.88连不上 ",
            "直连peer=[2408:8207:1a2b:3c4d::99]:54321 ",
            "票据ticket=tkt_888 leaseId=lease_777 serverCert: MIIDCert currentPassword=secret_pw ",
            r#"{"privateKey": "MIIEvKey", "leaseId": "lease_json"} "#,
            r"C:\Users\John Doe\AppData\Local\PiuLink\id_rsa ",
            "-----BEGIN PRIVATE KEY-----\nSECRET_PEM_BODY_12345\n-----END PRIVATE KEY-----"
        );
        let sanitized = sanitize_app_only_description(raw);
        for leaked in [
            "FAKE_INVITE_TOKEN_999",
            "r111",
            "s444",
            "e555",
            "203.0.113.88",
            "2408:8207",
            "3c4d::99",
            "tkt_888",
            "lease_777",
            "MIIDCert",
            "secret_pw",
            "MIIEvKey",
            "lease_json",
            "John Doe",
            "Doe\\AppData",
            "id_rsa",
            "SECRET_PEM_BODY_12345",
        ] {
            assert!(
                !sanitized.contains(leaked),
                "sanitize_app_only_description leaked {leaked:?} in: {sanitized}"
            );
        }
    }

    #[test]
    fn diagnostics_endpoint_uses_canonical_rendezvous_origin() {
        assert!(ENDPOINT.starts_with(super::super::OFFICIAL_RENDEZVOUS_ORIGIN));
        assert_eq!(
            ENDPOINT,
            "https://piulink.atipiu.org:8443/piulink/v1/diagnostics"
        );
    }

    #[test]
    fn project_rejects_out_of_range_timestamps() {
        assert!(project(r#"{"ts":"1999-12-31T23:59:59Z","event":"app.start"}"#).is_none());
        assert!(project(r#"{"ts":"2101-01-01T00:00:00Z","event":"app.start"}"#).is_none());
        assert!(project(r#"{"ts":"2026-12-16T01:00:00Z","event":"app.start"}"#).is_some());
    }

    #[test]
    fn upload_retries_on_transient_503() {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}", server.local_addr().unwrap());
        let approved = serde_json::json!({"description":"retry", "events":[{"time":1765850000,"code":"app.start"}]});
        let fixture = std::thread::spawn(move || {
            for attempt in 0..2 {
                let (mut stream, _) = server.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" { break; }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("Content-Length") {
                            length = value.trim().parse::<usize>().unwrap_or(0);
                        }
                    }
                }
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                if attempt == 0 {
                    stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n").unwrap();
                } else {
                    stream.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 20\r\n\r\naabbccddeeff00112233").unwrap();
                }
            }
        });
        assert_eq!(upload_value(&approved, &endpoint).unwrap(), "aabbccddeeff00112233");
        fixture.join().unwrap();
    }

    #[test]
    fn project_extracts_reason_elapsed_and_session_symbol() {
        let line = r#"{"ts":"2026-12-16T10:00:00Z","level":"ERR","event":"connect.ended","detail":"s_deadbeef ms=1420 player_exit: 1 (d3d11 init timeout)"}"#;
        let projected = project(line).expect("valid log line");
        assert_eq!(projected.code, "connect.ended");
        assert_eq!(projected.reason.as_deref(), Some("timeout"));
        assert_eq!(projected.elapsed_ms, Some(1420));
        assert_eq!(projected.symbol.as_deref(), Some("s_deadbeef"));

        let fallback_line = r#"{"ts":"2026-12-16T10:00:00Z","level":"ERR","event":"connect.ended","detail":"player_exit: 1"}"#;
        let projected_fallback = project(fallback_line).expect("valid player_exit line");
        assert_eq!(projected_fallback.symbol.as_deref(), Some("player_exit_1"));
        assert_eq!(projected_fallback.level.as_deref(), Some("error"));
    }

    #[test]
    fn project_omits_reason_and_symbol_on_non_error_events() {
        let info_line = r#"{"ts":"2026-12-16T10:00:00Z","level":"INFO","event":"app.event","detail":"s_deadbeef timeout player_exit: 1"}"#;
        let projected = project(info_line).expect("valid info line");
        assert_eq!(projected.code, "app.event");
        assert_eq!(projected.level.as_deref(), Some("info"));
        assert!(projected.reason.is_none());
        assert!(projected.symbol.is_none());
    }

    #[test]
    fn select_priority_window_preserves_errors_under_info_flood() {
        let mut events = Vec::new();
        let mut err_ev = Event::basic(1770000001, "connect.p2p".into());
        err_ev.level = Some("error".into());
        err_ev.reason = Some("timeout".into());
        events.push(err_ev);
        for i in 0..80 {
            let mut info_ev = Event::basic(1770000010 + i, "app.event".into());
            info_ev.level = Some("info".into());
            events.push(info_ev);
        }
        let selected = select_priority_window(events, 20);
        assert_eq!(selected.len(), 20);
        assert_eq!(selected[0].code, "connect.p2p");
        assert_eq!(selected[0].reason.as_deref(), Some("timeout"));
    }

    #[test]
    fn prune_directory_enforces_7_day_retention_and_total_cap() {
        let dir = std::env::temp_dir().join(format!("piulink-logs-prune-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let now = SystemTime::now();
        let write_with_age = |name: &str, size: usize, age_secs: u64| {
            let path = dir.join(name);
            fs::write(&path, vec![b'x'; size]).unwrap();
            let file = OpenOptions::new().write(true).open(&path).unwrap();
            let times = fs::FileTimes::new().set_modified(now - Duration::from_secs(age_secs));
            file.set_times(times).unwrap();
        };

        write_with_age("piulink-client-20261201-rust-00.jsonl", 100, 8 * 24 * 3600);
        write_with_age("piulink-client-20261214-rust-00.jsonl", 60, 2 * 24 * 3600);
        write_with_age("piulink-client-20261215-rust-00.jsonl", 60, 24 * 3600);
        write_with_age("piulink-client-20261216-rust-00.jsonl", 60, 60);

        prune_directory(&dir, now, Duration::from_secs(7 * 24 * 3600), 150).unwrap();
        assert!(!dir.join("piulink-client-20261201-rust-00.jsonl").exists());
        assert!(!dir.join("piulink-client-20261214-rust-00.jsonl").exists());
        assert!(dir.join("piulink-client-20261216-rust-00.jsonl").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_compatible_payload_strips_detail_and_caps_16kib_preserving_scrubbed_description() {
        let mut events = Vec::new();
        for i in 0..160 {
            events.push(serde_json::json!({
                "time": 1765850000 + i,
                "code": if i == 0 { "connect.p2p" } else { "app.event" },
                "level": if i == 0 { "error" } else { "info" },
                "reason": if i == 0 { serde_json::json!("timeout") } else { serde_json::Value::Null },
                "symbol": format!("com.example.VeryLongSymbolNameForLegacyBudgetTrimmingTestCase_{i:03}"),
                "detail": "x".repeat(200),
            }));
        }
        let scrubbed_desc = sanitize_app_only_description("connect 192.168.1.40 failed");
        let payload = serde_json::json!({
            "schema": 1,
            "platform": "windows-client",
            "version": "0.3.394",
            "description": scrubbed_desc,
            "events": events,
        });
        assert!(serde_json::to_vec(&payload).unwrap().len() > LEGACY_MAX_PAYLOAD_BYTES);

        let legacy_bytes = legacy_compatible_payload(&payload).unwrap();
        assert!(legacy_bytes.len() <= LEGACY_MAX_PAYLOAD_BYTES);
        let legacy: serde_json::Value = serde_json::from_slice(&legacy_bytes).unwrap();
        assert_eq!(legacy["description"], serde_json::json!("connect [ip] failed"));
        let out_events = legacy["events"].as_array().unwrap();
        assert!(!out_events.is_empty());
        assert!(out_events.iter().all(|e| e.get("detail").is_none()));
        assert_eq!(out_events[0]["code"], "connect.p2p");
    }

    #[test]
    fn upload_retries_once_with_legacy_payload_on_400() {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}", server.local_addr().unwrap());
        let mut events = Vec::new();
        for i in 0..70 {
            events.push(serde_json::json!({
                "time": 1765850000 + i,
                "code": "connect.p2p",
                "level": "error",
                "reason": "timeout",
                "detail": format!("detail_{i}_{}", "d".repeat(200)),
            }));
        }
        let payload = serde_json::json!({
            "schema": 1,
            "platform": "windows-client",
            "version": "0.3.394",
            "description": "connect [ip]",
            "events": events,
        });
        let raw_len = serde_json::to_vec(&payload).unwrap().len();
        assert!(raw_len > LEGACY_MAX_PAYLOAD_BYTES && raw_len <= MAX_PAYLOAD_BYTES);

        let fixture = std::thread::spawn(move || {
            let mut seen_bodies = Vec::new();
            for attempt in 0..2 {
                let (mut stream, _) = server.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" { break; }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("Content-Length") {
                            length = value.trim().parse::<usize>().unwrap_or(0);
                        }
                    }
                }
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                seen_bodies.push(bytes);
                if attempt == 0 {
                    stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n").unwrap();
                } else {
                    stream.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 20\r\n\r\n11223344556677889900").unwrap();
                }
            }
            seen_bodies
        });
        assert_eq!(upload_value(&payload, &endpoint).unwrap(), "11223344556677889900");
        let bodies = fixture.join().unwrap();
        assert_eq!(bodies.len(), 2);
        assert!(bodies[0].len() > LEGACY_MAX_PAYLOAD_BYTES);
        assert!(bodies[1].len() <= LEGACY_MAX_PAYLOAD_BYTES);
        let retry_json: serde_json::Value = serde_json::from_slice(&bodies[1]).unwrap();
        assert!(retry_json["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e.get("detail").is_none()));
    }

    #[test]
    fn upload_retries_once_with_legacy_payload_on_413_for_large_report() {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}", server.local_addr().unwrap());
        let mut events = Vec::new();
        for i in 0..70 {
            events.push(serde_json::json!({
                "time": 1765850000 + i,
                "code": "connect.p2p",
                "level": "error",
                "reason": "timeout",
                "detail": format!("detail_{i}_{}", "d".repeat(200)),
            }));
        }
        let payload = serde_json::json!({
            "schema": 1,
            "platform": "windows-client",
            "version": "0.3.404",
            "description": "connect [ip]",
            "events": events,
        });
        let raw_len = serde_json::to_vec(&payload).unwrap().len();
        assert!(raw_len > LEGACY_MAX_PAYLOAD_BYTES && raw_len <= MAX_PAYLOAD_BYTES);

        let fixture = std::thread::spawn(move || {
            let mut seen_bodies = Vec::new();
            for attempt in 0..2 {
                let (mut stream, _) = server.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" { break; }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("Content-Length") {
                            length = value.trim().parse::<usize>().unwrap_or(0);
                        }
                    }
                }
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                seen_bodies.push(bytes);
                if attempt == 0 {
                    stream.write_all(b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\n\r\n").unwrap();
                } else {
                    stream.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 20\r\n\r\n11223344556677889900").unwrap();
                }
            }
            seen_bodies
        });
        assert_eq!(upload_value(&payload, &endpoint).unwrap(), "11223344556677889900");
        let bodies = fixture.join().unwrap();
        assert_eq!(bodies.len(), 2);
        assert!(bodies[0].len() > LEGACY_MAX_PAYLOAD_BYTES);
        assert!(bodies[1].len() <= LEGACY_MAX_PAYLOAD_BYTES);
    }

    #[test]
    fn upload_does_not_retry_400_more_than_once() {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}", server.local_addr().unwrap());
        let payload = serde_json::json!({
            "schema": 1,
            "platform": "windows-client",
            "version": "0.3.394",
            "events": [{"time": 1765850000, "code": "app.start", "detail": "hello"}],
        });
        let fixture = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = server.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" { break; }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("Content-Length") {
                            length = value.trim().parse::<usize>().unwrap_or(0);
                        }
                    }
                }
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n").unwrap();
            }
        });
        let err = upload_value(&payload, &endpoint).unwrap_err();
        assert!(err.contains("HTTP 400"));
        fixture.join().unwrap();
    }

    #[test]
    fn extract_symbol_prefers_stage_token_over_session_id() {
        assert_eq!(
            extract_symbol("s_deadbeef ms=3021 stage=tcp_connect host: timed out").as_deref(),
            Some("tcp_connect")
        );
        assert_eq!(
            extract_symbol("s_deadbeef ms=5120 stage=http_headers host: timed out").as_deref(),
            Some("http_headers")
        );
        assert_eq!(
            extract_symbol("s_deadbeef ms=900 host: timed out").as_deref(),
            Some("s_deadbeef")
        );
    }
}
