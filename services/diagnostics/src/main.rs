use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

const ROUTE_PATH: &str = "/piulink/v1/diagnostics";
const TICKETS_ROUTE_PATH: &str = "/piulink/v1/tickets";
const PUBLIC_TICKETS_FILE: &str = "public_tickets.json";
const MAX_PUBLIC_TICKETS: usize = 10;
const MAX_TICKET_BODY: usize = 16 * 1024;
const MAX_BODY: usize = 32 * 1024;
const MAX_DESCRIPTION: usize = 500;
const MAX_DETAIL: usize = 240;
const MAX_REPORTS: usize = 2048;
const RETENTION_SECS: u64 = 14 * 24 * 3600;
const DAILY_BYTES: i64 = 8 * 1024 * 1024;
const MONTHLY_BYTES: i64 = 64 * 1024 * 1024;
const MAX_CONCURRENCY: usize = 8;
const MAX_TICKET_READ_CONCURRENCY: usize = 8;
const ALLOWED_GITHUB_ISSUE_PREFIX: &str = "https://github.com/ATIpiu/PiuLink-Community/issues/";
const EVENT_LIST: &str = include_str!("../events.txt");

fn allowed_codes() -> &'static HashSet<&'static str> {
    static CODES: OnceLock<HashSet<&'static str>> = OnceLock::new();
    CODES.get_or_init(|| EVENT_LIST.split_whitespace().collect())
}

fn allowed_platforms() -> &'static HashSet<&'static str> {
    static PLATFORMS: OnceLock<HashSet<&'static str>> = OnceLock::new();
    PLATFORMS.get_or_init(|| {
        [
            "android",
            "ios",
            "windows-host",
            "windows-client",
            "macos-client",
            "macos-host",
            "linux-host",
            "linux-client",
            "harmony-client",
            "piulink-support",
            "web",
        ]
        .into_iter()
        .collect()
    })
}

fn allowed_libraries() -> &'static HashSet<&'static str> {
    static LIBS: OnceLock<HashSet<&'static str>> = OnceLock::new();
    LIBS.get_or_init(|| {
        [
            "ios_app",
            "libmoonlight_core.so",
            "libgojni.so",
            "libc.so",
            "libart.so",
            "libmediandk.so",
            "libstagefright.so",
        ]
        .into_iter()
        .collect()
    })
}

fn allowed_reasons() -> &'static HashSet<&'static str> {
    static REASONS: OnceLock<HashSet<&'static str>> = OnceLock::new();
    REASONS.get_or_init(|| {
        [
            "timeout",
            "dns",
            "refused",
            "tls",
            "unreachable",
            "rejected",
            "offline",
            "invalid",
            "protocol",
            "unknown",
            "cancelled",
            "permission",
            "busy",
            "unsupported",
            "codec",
            "display",
            "audio",
            "service",
            "nat",
            "proxy",
            "crash",
            "not_installed",
        ]
        .into_iter()
        .collect()
    })
}

struct Patterns {
    version: Regex,
    symbol: Regex,
    report_file: Regex,
    receipt: Regex,
    pem_block: Regex,
    pem_header: Regex,
    url: Regex,
    invite_frag: Regex,
    secret_json: Regex,
    secret_kv: Regex,
    bearer_hdr: Regex,
    email: Regex,
    ipv4: Regex,
    ipv6: Regex,
    quoted_win_path: Regex,
    win_path: Regex,
    unix_path: Regex,
    unc_path: Regex,
}

fn patterns() -> &'static Patterns {
    static PATS: OnceLock<Patterns> = OnceLock::new();
    PATS.get_or_init(|| Patterns {
        version: Regex::new(r"^[0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,5}$").unwrap(),
        symbol: Regex::new(r"^[A-Za-z_$][A-Za-z0-9_.$]{0,158}$").unwrap(),
        report_file: Regex::new(r"^[a-f0-9]{20}\.json$").unwrap(),
        receipt: Regex::new(r"^[a-f0-9]{20}$").unwrap(),
        pem_block: Regex::new(
            r"(?is)-----BEGIN [A-Z0-9 _-]+-----.*?-----END [A-Z0-9 _-]+-----",
        )
        .unwrap(),
        pem_header: Regex::new(
            r"(?i)-----BEGIN (?:[A-Z0-9 _-]*?(?:PRIVATE KEY|CERTIFICATE)|[A-Z0-9 _-]+)-----[A-Za-z0-9+/=_\s-]*",
        )
        .unwrap(),
        url: Regex::new(r#"(?i)(?:https?|piulink|rtsp|ws|wss)://[\x21-\x7e&&[^"'<>]]+"#).unwrap(),
        invite_frag: Regex::new(
            r"(?i)(?:/(?:join|invite|pair|web))?#(?:[A-Za-z0-9_-]{12,}(?:\.[A-Za-z0-9_-]{2,}){0,6}|[A-Za-z0-9_-]{4,}(?:\.[A-Za-z0-9_-]{4,}){2,6})",
        )
        .unwrap(),
        secret_json: Regex::new(
            r#"(?i)"(password|passwd|pwd|passcode|current_?password|temp_?password|secret|secret_?key|client_?secret|private_?key|public_?key|server_?cert|client_?cert|cert|certificate|transport_?key|token|access_?token|refresh_?token|session_?token|auth_?token|id_?token|x-piulink-token|cookie|set-cookie|session|session_?id|session_?key|permit|pin|pairing_?pin|auth|authorization|x-meshauth|bearer|invite|invite_?code|apikey|api_?key|ticket|lease_?id|proof|credential|hmac|signature|jwt)"\s*:\s*"(?:\\.|[^"\\])*""#,
        )
        .unwrap(),
        secret_kv: Regex::new(
            r#"(?i)(?-u:\b)(password|passwd|pwd|passcode|current_?password|temp_?password|secret|secret_?key|client_?secret|private_?key|public_?key|server_?cert|client_?cert|cert|certificate|transport_?key|token|access_?token|refresh_?token|session_?token|auth_?token|id_?token|x-piulink-token|cookie|set-cookie|session|session_?id|session_?key|permit|pin|pairing_?pin|auth|authorization|x-meshauth|bearer|invite|invite_?code|apikey|api_?key|ticket|lease_?id|proof|credential|hmac|signature|jwt)\s*([:=])\s*[^\s,;"'&)}\]]+"#,
        )
        .unwrap(),
        bearer_hdr: Regex::new(r"(?i)(?-u:\b)(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]{8,}").unwrap(),
        email: Regex::new(r"(?i)(?-u:\b)[A-Z0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}(?-u:\b)").unwrap(),
        ipv4: Regex::new(
            r"(?-u:\b)(?:(?:25[0-5]|2[0-4]\d|1\d{2}|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d{2}|[1-9]?\d)(?::\d{1,5})?(?-u:\b)",
        )
        .unwrap(),
        ipv6: Regex::new(
            r"(?i)(?:\[(?:[0-9a-f]{0,4}:){2,7}(?:[0-9a-f]{0,4}|\[ip\])(?:%[a-z0-9._-]+)?\](?::\d{1,5})?|(?:[0-9a-f]{1,4}:){2,7}[0-9a-f]{1,4}(?:%[a-z0-9._-]+)?|(?:[0-9a-f]{0,4}:){1,6}:(?:[0-9a-f]{0,4}:){0,5}(?:[0-9a-f]{1,4}|\[ip\])(?:%[a-z0-9._-]+)?)",
        )
        .unwrap(),
        quoted_win_path: Regex::new(
            r#"(?i)(["'])[a-z]:[\\/](?:users|documents and settings)[\\/][^"'\r\n]+(["'])"#,
        )
        .unwrap(),
        win_path: Regex::new(
            r#"(?i)[a-z]:[\\/](?:users|documents and settings)[\\/](?:[^\s"'<>\\\/:]+(?: [^\s"'<>\\\/:]+){0,3}[\\/])*[^\s"'<>]+"#,
        )
        .unwrap(),
        unix_path: Regex::new(
            r#"(?:/Users/|/home/|/root/|/data/user/|/storage/emulated/|/var/mobile/|/private/var/)(?:[^\s"'<>\\\/:]+(?: [^\s"'<>\\\/:]+){0,2}/)*[^\s"'<>]+"#,
        )
        .unwrap(),
        unc_path: Regex::new(r#"\\\\[^\s"'<>]+"#).unwrap(),
    })
}

fn has_version_context(text: &str, start: usize) -> bool {
    let prefix = &text[..start];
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

fn scrub_sensitive(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let p = patterns();
    let s = p.pem_block.replace_all(raw, "[redacted]");
    let s = p.pem_header.replace_all(&s, "[redacted]");
    let s = p.url.replace_all(&s, "[url]");
    let s = p.invite_frag.replace_all(&s, "[redacted]");
    let s = p.bearer_hdr.replace_all(&s, "$1 [redacted]");
    let s = p.secret_json.replace_all(&s, "\"$1\": \"[redacted]\"");
    let s = p.secret_kv.replace_all(&s, "$1$2[redacted]");
    let s = p.email.replace_all(&s, "[email]");
    let s = p.quoted_win_path.replace_all(&s, "$1[path]$2");
    let s = p.win_path.replace_all(&s, "[path]");
    let s = p.unix_path.replace_all(&s, "[path]");
    let s = p.unc_path.replace_all(&s, "[path]");
    let s_ref = s.as_ref();
    let s = p.ipv4.replace_all(s_ref, |caps: &regex::Captures<'_>| {
        let m = caps.get(0).unwrap();
        if has_version_context(s_ref, m.start()) {
            m.as_str().to_owned()
        } else {
            "[ip]".to_owned()
        }
    });
    let s = p.ipv6.replace_all(&s, "[ip]");
    s.into_owned()
}

fn sanitize_detail(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut collapsed = String::with_capacity(trimmed.len());
    let mut last_space = false;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            if !last_space && !collapsed.is_empty() {
                collapsed.push(' ');
                last_space = true;
            }
            continue;
        }
        if ch.is_control() {
            continue;
        }
        collapsed.push(ch);
        last_space = false;
    }
    let scrubbed = scrub_sensitive(collapsed.trim());
    scrubbed.trim().chars().take(MAX_DETAIL).collect::<String>().trim().to_owned()
}

fn normalize_platform(raw: &str) -> String {
    let p = raw.trim().to_ascii_lowercase();
    if p == "harmony" || p == "harmonyos" {
        "harmony-client".to_owned()
    } else {
        p
    }
}

fn normalize_version(raw: &str) -> String {
    let mut v = raw.trim();
    v = v.strip_prefix('v').or_else(|| v.strip_prefix('V')).unwrap_or(v);
    if let Some(idx) = v.find(['-', '+']) {
        if idx > 0 {
            v = &v[..idx];
        }
    }
    v.to_owned()
}

fn normalize_level(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" => Some(""),
        "debug" | "dbg" => Some("debug"),
        "info" | "inf" => Some("info"),
        "warn" | "warning" => Some("warning"),
        "err" | "error" | "fatal" | "severe" => Some("error"),
        _ => None,
    }
}

fn level_rank(level: &str) -> i32 {
    match level {
        "debug" => 0,
        "info" => 1,
        "warning" => 2,
        "error" => 3,
        _ => 1,
    }
}

fn allows_reason(code: &str) -> bool {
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

fn allows_symbol(code: &str) -> bool {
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    time: i64,
    code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<i32>,
    #[serde(default, rename = "elapsedMs", skip_serializing_if = "Option::is_none")]
    elapsed_ms: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    symbol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    build: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    schema: i32,
    platform: String,
    version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    events: Vec<Event>,
}

impl Report {
    fn joint_client_receipt(&self) -> Option<&str> {
        if !self.platform.ends_with("-host") {
            return None;
        }
        let id = self.description.as_deref()?
            .strip_prefix("joint-upload correlation=")?
            .split_ascii_whitespace().next()?;
        patterns().receipt.is_match(id).then_some(id)
    }

    fn normalize_and_validate(&mut self) -> Result<(), &'static str> {
        let p = patterns();
        if self.schema != 1 {
            return Err("schema must be 1");
        }
        self.platform = normalize_platform(&self.platform);
        if !allowed_platforms().contains(self.platform.as_str()) {
            return Err("unsupported platform");
        }
        self.version = normalize_version(&self.version);
        if !p.version.is_match(&self.version) {
            return Err("invalid version");
        }
        if self.events.is_empty() || self.events.len() > 96 {
            return Err("events count must be 1..96");
        }
        if let Some(ref desc) = self.description {
            let trimmed = desc.trim();
            if trimmed.chars().count() > MAX_DESCRIPTION
                || trimmed
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
            {
                return Err("invalid description");
            }
            let scrubbed = scrub_sensitive(trimmed);
            let final_desc: String = scrubbed.trim().chars().take(MAX_DESCRIPTION).collect();
            let final_desc = final_desc.trim().to_owned();
            self.description = if final_desc.is_empty() {
                None
            } else {
                Some(final_desc)
            };
        }
        for e in &mut self.events {
            if !allowed_codes().contains(e.code.as_str()) {
                return Err("unknown event code");
            }
            if !(946_684_800..=4_102_444_800).contains(&e.time) {
                return Err("invalid event timestamp");
            }
            if let Some(ref raw_lvl) = e.level {
                let norm = normalize_level(raw_lvl).ok_or("invalid event level")?;
                e.level = if norm.is_empty() {
                    None
                } else {
                    Some(norm.to_owned())
                };
            }
            if let Some(port) = e.port {
                if !(0..=65535).contains(&port) {
                    return Err("invalid event port");
                }
                if port == 0 {
                    e.port = None;
                }
            }
            if let Some(ms) = e.elapsed_ms {
                if !(0..=86_400_000).contains(&ms) {
                    return Err("invalid event elapsedMs");
                }
            }
            if let Some(status) = e.status {
                if status == 0 {
                    e.status = None;
                } else if !(100..=599).contains(&status) {
                    return Err("invalid event status");
                }
            }
            if let Some(ref raw_reason) = e.reason {
                let norm = raw_reason.trim().to_ascii_lowercase();
                if norm.is_empty() {
                    e.reason = None;
                } else if !allows_reason(&e.code) || !allowed_reasons().contains(norm.as_str()) {
                    return Err("invalid event reason");
                } else {
                    e.reason = Some(norm);
                }
            }
            let connection = e.code.starts_with("connect.");
            let val = e.value.unwrap_or(0);
            if connection {
                if !(i32::MIN as i64..=i32::MAX as i64).contains(&val) {
                    return Err("invalid connection value");
                }
            } else if val < 0 || (val > 1_000_000 && e.code != "crash.native_frame") || val > i32::MAX as i64 {
                return Err("invalid event value");
            }
            if e.code == "crash.native_frame" {
                let sym = e.symbol.as_deref().unwrap_or("");
                if !allowed_libraries().contains(sym) {
                    return Err("invalid native_frame library");
                }
            } else if let Some(ref sym) = e.symbol {
                if sym.is_empty() {
                    e.symbol = None;
                } else if !allows_symbol(&e.code) || !p.symbol.is_match(sym) {
                    return Err("invalid event symbol");
                }
            }
            if let Some(ref raw_build) = e.build {
                let norm = normalize_version(raw_build);
                if norm.is_empty() {
                    e.build = None;
                } else if !p.version.is_match(&norm) {
                    return Err("invalid event build");
                } else {
                    e.build = Some(norm);
                }
            }
            if let Some(ref raw_detail) = e.detail {
                let clean = sanitize_detail(raw_detail);
                e.detail = if clean.is_empty() { None } else { Some(clean) };
            }
        }
        Ok(())
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Usage {
    #[serde(rename = "Day", default)]
    day: String,
    #[serde(rename = "Month", default)]
    month: String,
    #[serde(rename = "Today", default)]
    today: i64,
    #[serde(rename = "ThisMonth", default)]
    this_month: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReportSummary {
    total_events: usize,
    error_count: usize,
    warning_count: usize,
    has_crash: bool,
    has_connection_failure: bool,
    has_detail: bool,
    highest_level: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueryReport {
    receipt: String,
    received_at: String,
    schema: i32,
    platform: String,
    version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    summary: ReportSummary,
    events: Vec<Event>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueryBatchResponse {
    reports: Vec<QueryReport>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    missing: Vec<String>,
}

fn infer_event_level(e: &Event) -> &'static str {
    if let Some(ref lvl) = e.level {
        match lvl.as_str() {
            "debug" => return "debug",
            "info" => return "info",
            "warning" => return "warning",
            "error" => return "error",
            _ => {}
        }
    }
    let code = e.code.as_str();
    if code == "legacy.warning"
        || code == "stream.android.video_stalled"
        || code.ends_with("cleanup_failed")
        || code.ends_with("notification_failed")
    {
        return "warning";
    }
    if code.starts_with("connect.")
        || code.starts_with("crash.")
        || code.starts_with("exit.")
        || code.ends_with(".error")
        || code.ends_with("_failed")
        || code.ends_with(".failed")
        || code.ends_with("_unhandled")
        || matches!(
            code,
            "pair.rejected"
                | "host.crash"
                | "host.service_stopped"
                | "host.port_blocked"
                | "host.credential_missing"
                | "host.gpu_error"
                | "legacy.severe"
                | "legacy.error"
                | "transfer.host.failed"
        )
    {
        return "error";
    }
    if code == "legacy.debug" {
        return "debug";
    }
    "info"
}

fn format_rfc3339(ts: SystemTime) -> String {
    OffsetDateTime::from(ts)
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned())
}

fn build_query_report(
    receipt: String,
    mod_time: SystemTime,
    r: Report,
    min_level: &str,
    priority_only: bool,
) -> QueryReport {
    let mut min_rank = if min_level.is_empty() {
        0
    } else {
        level_rank(min_level)
    };
    if priority_only && min_rank < level_rank("warning") {
        min_rank = level_rank("warning");
    }

    let mut summary = ReportSummary {
        total_events: r.events.len(),
        error_count: 0,
        warning_count: 0,
        has_crash: false,
        has_connection_failure: false,
        has_detail: false,
        highest_level: "debug".to_owned(),
        top_error: None,
    };
    let mut highest_rank = -1;
    let mut top_err_rank = -1;
    let mut top_err_time = i64::MIN;
    let mut filtered = Vec::with_capacity(r.events.len());

    for mut e in r.events {
        let lvl = infer_event_level(&e);
        e.level = Some(lvl.to_owned());
        let rank = level_rank(lvl);
        if rank > highest_rank {
            highest_rank = rank;
            summary.highest_level = lvl.to_owned();
        }
        if e.detail.as_deref().is_some_and(|d| !d.is_empty()) {
            summary.has_detail = true;
        }
        match lvl {
            "error" => summary.error_count += 1,
            "warning" => summary.warning_count += 1,
            _ => {}
        }
        if e.code.starts_with("crash.") || e.code.starts_with("exit.") || e.code == "host.crash" {
            summary.has_crash = true;
        }
        if e.code.starts_with("connect.") || e.code.starts_with("p2p.") || e.code.starts_with("pair.") {
            summary.has_connection_failure = true;
        }
        if rank >= level_rank("warning")
            && (rank > top_err_rank || (rank == top_err_rank && e.time >= top_err_time))
        {
            top_err_rank = rank;
            top_err_time = e.time;
            let mut parts = vec![e.code.clone()];
            if let Some(ref r) = e.reason {
                parts.push(format!("reason={r}"));
            }
            if let Some(st) = e.status {
                parts.push(format!("status={st}"));
            }
            if let Some(ref sym) = e.symbol {
                parts.push(format!("symbol={sym}"));
            }
            if let Some(ref d) = e.detail {
                parts.push(format!("detail={d}"));
            }
            summary.top_error = Some(parts.join(" "));
        }
        if rank >= min_rank || (priority_only && matches!(e.code.as_str(), "diag.snapshot" | "host.health")) {
            filtered.push(e);
        }
    }
    if highest_rank < 0 {
        summary.highest_level = "info".to_owned();
    }

    QueryReport {
        receipt,
        received_at: format_rfc3339(mod_time),
        schema: r.schema,
        platform: r.platform,
        version: r.version,
        description: r.description,
        summary,
        events: filtered,
    }
}

struct Semaphore {
    state: Mutex<usize>,
    cvar: Condvar,
}

impl Semaphore {
    fn new(limit: usize) -> Self {
        Self {
            state: Mutex::new(limit),
            cvar: Condvar::new(),
        }
    }

    fn try_acquire(self: &Arc<Self>) -> Option<SemaphoreGuard> {
        let mut avail = self.state.lock().ok()?;
        if *avail == 0 {
            return None;
        }
        *avail -= 1;
        Some(SemaphoreGuard {
            sem: Arc::clone(self),
        })
    }
}

struct SemaphoreGuard {
    sem: Arc<Semaphore>,
}

impl Drop for SemaphoreGuard {
    fn drop(&mut self) {
        if let Ok(mut avail) = self.sem.state.lock() {
            *avail += 1;
            self.sem.cvar.notify_one();
        }
    }
}

#[derive(Hash, Eq, PartialEq)]
enum PeerKey {
    V4([u8; 4]),
    V6([u8; 8]),
}

fn peer_key(ip: IpAddr) -> PeerKey {
    match ip {
        IpAddr::V4(v4) => PeerKey::V4(v4.octets()),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                PeerKey::V4(v4.octets())
            } else {
                let oct = v6.octets();
                PeerKey::V6([oct[0], oct[1], oct[2], oct[3], oct[4], oct[5], oct[6], oct[7]])
            }
        }
    }
}

struct CollectorState {
    minute: u64,
    total: usize,
    stored: usize,
    // Immutable reports. Cache negatives too, so regular pruning only
    // re-reads records that were not already indexed in this process.
    joint_clients: HashMap<String, Option<String>>,
    peers: HashMap<PeerKey, usize>,
}

struct Collector {
    dir: PathBuf,
    state: Mutex<CollectorState>,
    slots: Arc<Semaphore>,
    ticket_read_slots: Arc<Semaphore>,
    tickets_cache: Mutex<Option<Vec<u8>>>,
    read_tokens: Vec<String>,
    ticket_write_tokens: Vec<String>,
    trusted_proxies: HashSet<IpAddr>,
}

fn load_trusted_proxies_from_env() -> HashSet<IpAddr> {
    let mut proxies = HashSet::new();
    if let Ok(raw) = std::env::var("PIULINK_DIAGNOSTICS_TRUSTED_PROXIES") {
        for part in raw.split([',', ' ', '\t', '\n', '\r']) {
            let trimmed = part.trim();
            if let Ok(ip) = trimmed.parse::<IpAddr>() {
                proxies.insert(ip);
            }
        }
    }
    proxies
}

fn load_tokens_from_env(env_vars: &[&str], file_var: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    for var in env_vars {
        if let Ok(env) = std::env::var(var) {
            if !env.trim().is_empty() {
                blocks.push(env);
            }
        }
    }
    if let Ok(file_path) = std::env::var(file_var) {
        let trimmed = file_path.trim();
        if !trimmed.is_empty() {
            if let Ok(data) = fs::read_to_string(trimmed) {
                blocks.push(data);
            }
        }
    }
    let mut seen = HashSet::new();
    let mut tokens = Vec::new();
    for block in blocks {
        for part in block.split([',', '\n', '\r']) {
            let tok = part.trim();
            if !tok.is_empty() && seen.insert(tok.to_owned()) {
                tokens.push(tok.to_owned());
            }
        }
    }
    tokens
}

fn load_read_tokens_from_env() -> Vec<String> {
    load_tokens_from_env(
        &["PIULINK_DIAGNOSTICS_READ_TOKEN"],
        "PIULINK_DIAGNOSTICS_READ_TOKEN_FILE",
    )
}

fn load_ticket_write_tokens_from_env() -> Vec<String> {
    load_tokens_from_env(
        &[
            "PIULINK_DIAGNOSTICS_TICKET_WRITE_TOKEN",
            "PIULINK_DIAGNOSTICS_TICKET_WRITE_TOKENS",
            "PIULINK_TICKET_WRITE_TOKENS",
        ],
        "PIULINK_DIAGNOSTICS_TICKET_WRITE_TOKEN_FILE",
    )
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn utc_day_month(now: SystemTime) -> (String, String) {
    let dt = OffsetDateTime::from(now);
    let day = format!(
        "{:04}-{:02}-{:02}",
        dt.year(),
        u8::from(dt.month()),
        dt.day()
    );
    let month = day[..7].to_owned();
    (day, month)
}

fn write_private_file(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

impl Collector {
    fn new(dir: PathBuf, slots: usize, read_tokens: Vec<String>) -> Self {
        Self {
            dir,
            state: Mutex::new(CollectorState {
                minute: 0,
                total: 0,
                stored: 0,
                joint_clients: HashMap::new(),
                peers: HashMap::new(),
            }),
            slots: Arc::new(Semaphore::new(slots)),
            ticket_read_slots: Arc::new(Semaphore::new(MAX_TICKET_READ_CONCURRENCY)),
            tickets_cache: Mutex::new(None),
            read_tokens,
            ticket_write_tokens: Vec::new(),
            trusted_proxies: HashSet::new(),
        }
    }

    fn with_ticket_write_tokens(mut self, tokens: Vec<String>) -> Self {
        self.ticket_write_tokens = tokens;
        self
    }

    fn with_trusted_proxies(mut self, proxies: impl IntoIterator<Item = IpAddr>) -> Self {
        self.trusted_proxies = proxies.into_iter().collect();
        self
    }

    fn is_trusted_proxy(&self, ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(v4) => v4.is_loopback() || self.trusted_proxies.contains(&ip),
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.to_ipv4_mapped().is_some_and(|v4| {
                        v4.is_loopback() || self.trusted_proxies.contains(&IpAddr::V4(v4))
                    })
                    || self.trusted_proxies.contains(&ip)
            }
        }
    }

    fn resolve_peer_ip(&self, req: &HttpRequest) -> Option<IpAddr> {
        if self.is_trusted_proxy(req.remote_ip) {
            req.header("x-piulink-peer")
                .and_then(|raw| raw.trim().parse::<IpAddr>().ok())
        } else {
            Some(req.remote_ip)
        }
    }

    fn admit(&self, ip: IpAddr, now: SystemTime) -> bool {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let minute = now
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() / 60)
            .unwrap_or(0);
        if st.minute != minute {
            st.minute = minute;
            st.total = 0;
            st.peers.clear();
        }
        let key = peer_key(ip);
        let peer_count = *st.peers.get(&key).unwrap_or(&0);
        if st.total >= 120 || peer_count >= 6 {
            return false;
        }
        *st.peers.entry(key).or_insert(0) += 1;
        st.total += 1;
        true
    }

    fn prune(&self, now: SystemTime) -> io::Result<()> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let cutoff = now
            .checked_sub(Duration::from_secs(RETENTION_SECS))
            .unwrap_or(UNIX_EPOCH);
        let mut count = 0usize;
        let mut retained = HashSet::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if !patterns().report_file.is_match(name_str) {
                continue;
            }
            let meta = entry.metadata()?;
            let mtime = meta.modified().unwrap_or(now);
            if mtime < cutoff {
                fs::remove_file(entry.path())?;
            } else {
                count += 1;
                let id = name_str.trim_end_matches(".json");
                if retained.len() < MAX_REPORTS {
                    retained.insert(id.to_owned());
                    if !st.joint_clients.contains_key(id) {
                        if let Some((report, _)) = self.load_report(id) {
                            st.joint_clients.insert(id.to_owned(), report.joint_client_receipt().map(str::to_owned));
                        }
                    }
                }
            }
        }
        st.joint_clients.retain(|id, _| retained.contains(id));
        st.stored = count;
        Ok(())
    }

    fn reserve(&self, now: SystemTime, mut length: i64) -> io::Result<bool> {
        let _guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.dir.join(".upload-budget");
        let mut used = match fs::read(&path) {
            Ok(data) => {
                let parsed: Usage = serde_json::from_slice(&data)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                if parsed.today < 0
                    || parsed.today > DAILY_BYTES
                    || parsed.this_month < 0
                    || parsed.this_month > MONTHLY_BYTES
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid upload budget",
                    ));
                }
                parsed
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Usage::default(),
            Err(e) => return Err(e),
        };
        let (day, month) = utc_day_month(now);
        if used.day != day {
            used.day = day;
            used.today = 0;
        }
        if used.month != month {
            used.month = month;
            used.this_month = 0;
        }
        if length < 0 {
            length = MAX_BODY as i64;
        }
        if length < 1024 {
            length = 1024;
        }
        if length > DAILY_BYTES - used.today || length > MONTHLY_BYTES - used.this_month {
            return Ok(false);
        }
        used.today += length;
        used.this_month += length;
        let data = serde_json::to_vec(&used)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        let tmp = self.dir.join(".upload-budget.tmp");
        write_private_file(&tmp, &data)?;
        fs::rename(&tmp, &path)?;
        Ok(true)
    }

    fn save(&self, r: &Report) -> io::Result<String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.stored >= MAX_REPORTS {
            return Err(io::Error::new(io::ErrorKind::Other, "report quota"));
        }
        let mut nonce = [0u8; 10];
        getrandom::getrandom(&mut nonce)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        let mut id = String::with_capacity(20);
        for b in nonce {
            id.push_str(&format!("{b:02x}"));
        }
        let target = self.dir.join(format!("{id}.json"));
        let temp = self.dir.join(".pending");
        let _ = fs::remove_file(&temp);
        let mut data = serde_json::to_vec(r)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        data.push(b'\n');
        write_private_file(&temp, &data)?;
        if let Err(e) = fs::hard_link(&temp, &target) {
            let _ = fs::remove_file(&temp);
            return Err(e);
        }
        fs::remove_file(&temp)?;
        st.stored += 1;
        st.joint_clients.insert(id.clone(), r.joint_client_receipt().map(str::to_owned));
        Ok(id)
    }

    fn load_report(&self, receipt: &str) -> Option<(Report, SystemTime)> {
        if !patterns().receipt.is_match(receipt) {
            return None;
        }
        let full = self.dir.join(format!("{receipt}.json"));
        let file = fs::File::open(&full).ok()?;
        let meta = file.metadata().ok()?;
        let max_report_bytes = (MAX_BODY * 2) as u64;
        if !meta.is_file() || meta.len() > max_report_bytes {
            return None;
        }
        let mut data = Vec::with_capacity(meta.len().min(max_report_bytes) as usize);
        file.take(max_report_bytes + 1).read_to_end(&mut data).ok()?;
        if data.len() as u64 > max_report_bytes {
            return None;
        }
        let rep: Report = serde_json::from_slice(&data).ok()?;
        let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
        Some((rep, mtime))
    }

    fn authorize_tokens(tokens: &[String], auth_header: Option<&str>) -> bool {
        if tokens.is_empty() {
            return false;
        }
        let Some(hdr) = auth_header else {
            return false;
        };
        let Some(bearer) = hdr.strip_prefix("Bearer ") else {
            return false;
        };
        if bearer.is_empty() {
            return false;
        }
        tokens
            .iter()
            .any(|tok| constant_time_eq(bearer.as_bytes(), tok.as_bytes()))
    }

    fn authorize_read(&self, auth_header: Option<&str>) -> bool {
        Self::authorize_tokens(&self.read_tokens, auth_header)
    }

    fn authorize_ticket_write(&self, auth_header: Option<&str>) -> bool {
        Self::authorize_tokens(&self.ticket_write_tokens, auth_header)
    }

    fn handle_request(&self, req: &HttpRequest) -> HttpResponse {
        let (path_only, raw_query) = match req.target.split_once('?') {
            Some((p, q)) => (p, q),
            None => (req.target.as_str(), ""),
        };

        if path_only == TICKETS_ROUTE_PATH {
            return self.handle_tickets(req, raw_query);
        }

        if req.method == "GET"
            && (path_only == ROUTE_PATH || path_only.starts_with(&format!("{ROUTE_PATH}/")))
        {
            return self.handle_read(req, path_only, raw_query);
        }
        if path_only != ROUTE_PATH || !raw_query.is_empty() {
            return HttpResponse::empty(404);
        }
        if req.method != "POST" {
            let allow = if self.read_tokens.is_empty() {
                "POST"
            } else {
                "GET, POST"
            };
            return HttpResponse::empty(405).with_header("Allow", allow);
        }
        let Some(peer) = self.resolve_peer_ip(req) else {
            return HttpResponse::bad_request("missing peer header");
        };
        if !self.admit(peer, SystemTime::now()) {
            return HttpResponse::empty(429).with_header("Retry-After", "60");
        }
        let content_type = req.header("content-type").unwrap_or("");
        let media = content_type.split(';').next().unwrap_or("").trim();
        let has_encoding = req
            .header("content-encoding")
            .is_some_and(|v| !v.trim().is_empty());
        if !media.eq_ignore_ascii_case("application/json") || has_encoding {
            return HttpResponse::empty(415);
        }
        if req.body_too_large || req.body.len() > MAX_BODY {
            return HttpResponse::empty(413);
        }
        let Some(_slot) = self.slots.try_acquire() else {
            return HttpResponse::empty(503);
        };

        let mut de = serde_json::Deserializer::from_slice(&req.body);
        let mut data: Report = match Report::deserialize(&mut de) {
            Ok(d) => d,
            Err(_) => return HttpResponse::bad_request("malformed json"),
        };
        if de.end().is_err() {
            return HttpResponse::bad_request("malformed json");
        }
        if let Err(reason) = data.normalize_and_validate() {
            return HttpResponse::bad_request(reason);
        }
        match self.reserve(SystemTime::now(), req.body.len() as i64) {
            Ok(true) => {}
            Ok(false) => return HttpResponse::empty(429).with_header("Retry-After", "86400"),
            Err(_) => return HttpResponse::empty(503),
        }
        match self.save(&data) {
            Ok(id) => HttpResponse::text(201, id),
            Err(_) => HttpResponse::empty(503),
        }
    }

    fn handle_read(&self, req: &HttpRequest, path_only: &str, raw_query: &str) -> HttpResponse {
        if self.read_tokens.is_empty() {
            return if path_only == ROUTE_PATH {
                HttpResponse::empty(405).with_header("Allow", "POST")
            } else {
                HttpResponse::empty(404)
            };
        }
        let Some(_slot) = self.slots.try_acquire() else {
            return HttpResponse::empty(503);
        };
        if !self.authorize_read(req.header("authorization")) {
            let peer = self.resolve_peer_ip(req).unwrap_or(req.remote_ip);
            if !self.admit(peer, SystemTime::now()) {
                return HttpResponse::empty(429).with_header("Retry-After", "60");
            }
            return HttpResponse::empty(401)
                .with_header("WWW-Authenticate", r#"Bearer realm="piulink-diagnostics""#);
        }

        let query = parse_query(raw_query);
        let min_level = match query.get("min_level").map(|s| s.trim()) {
            None | Some("") => "",
            Some(raw) => match normalize_level(raw) {
                Some(norm) => norm,
                None => return HttpResponse::bad_request("invalid min_level"),
            },
        };
        let priority_only = query
            .get("priority_only")
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));

        // Single receipt lookup
        let prefix = format!("{ROUTE_PATH}/");
        if let Some(receipt) = path_only.strip_prefix(&prefix) {
            if !patterns().receipt.is_match(receipt) {
                return HttpResponse::bad_request("invalid receipt");
            }
            let Some((rep, mtime)) = self.load_report(receipt) else {
                return HttpResponse::empty(404);
            };
            let qr = build_query_report(receipt.to_owned(), mtime, rep, min_level, priority_only);
            return HttpResponse::json(200, &qr);
        }

        // Correlation is a lookup aid, never an authorization credential.
        // Read authorization above applies to both sides. Preserve the client
        // first and bound returned reports like the existing batch endpoint.
        if let Some(raw) = query.get("correlation") {
            let id = raw.trim();
            if !patterns().receipt.is_match(id) || query.contains_key("receipts") {
                return HttpResponse::bad_request("invalid correlation");
            }
            let Some((client, mtime)) = self.load_report(id) else {
                return HttpResponse::empty(404);
            };
            let host_ids: Vec<_> = self.state.lock().unwrap_or_else(|e| e.into_inner())
                .joint_clients.iter()
                .filter(|(host_id, client_id)| host_id.as_str() != id && client_id.as_deref() == Some(id))
                .map(|(host_id, _)| host_id.clone()).collect();
            let mut reports = vec![build_query_report(id.to_owned(), mtime, client, min_level, priority_only)];
            // Select by timestamp before loading the bodies. Even repeated
            // retries with one receipt must keep the batch bounded.
            let mut hosts = host_ids.into_iter().filter_map(|host_id| {
                let time = fs::metadata(self.dir.join(format!("{host_id}.json"))).ok()?.modified().ok()?;
                Some((time, host_id))
            }).collect::<Vec<_>>();
            hosts.sort_unstable_by(|a, b| b.cmp(a));
            for (_, host_id) in hosts {
                let Some((host, time)) = self.load_report(&host_id) else { continue };
                if host.joint_client_receipt() != Some(id) {
                    continue;
                }
                reports.push(build_query_report(host_id, time, host, min_level, priority_only));
                if reports.len() == 8 {
                    break;
                }
            }
            return HttpResponse::json(200, &QueryBatchResponse { reports, missing: Vec::new() });
        }

        // Batch lookup
        if let Some(raw_receipts) = query.get("receipts").map(|s| s.trim()).filter(|s| !s.is_empty()) {
            let parts: Vec<&str> = raw_receipts.split(',').collect();
            if parts.len() > 8 {
                return HttpResponse::bad_request("too many receipts (max 8)");
            }
            let mut resp = QueryBatchResponse {
                reports: Vec::with_capacity(parts.len()),
                missing: Vec::new(),
            };
            let mut seen = HashSet::new();
            for part in parts {
                let id = part.trim();
                if id.is_empty() {
                    continue;
                }
                if !patterns().receipt.is_match(id) {
                    return HttpResponse::bad_request("invalid receipt in receipts list");
                }
                if !seen.insert(id.to_owned()) {
                    continue;
                }
                match self.load_report(id) {
                    Some((rep, mtime)) => resp.reports.push(build_query_report(
                        id.to_owned(),
                        mtime,
                        rep,
                        min_level,
                        priority_only,
                    )),
                    None => resp.missing.push(id.to_owned()),
                }
            }
            return HttpResponse::json(200, &resp);
        }

        // List recent
        let platform_filter = match query.get("platform").map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let norm = normalize_platform(raw);
                if !allowed_platforms().contains(norm.as_str()) {
                    return HttpResponse::bad_request("invalid platform");
                }
                Some(norm)
            }
            None => None,
        };
        let since_unix: i64 = match query.get("since").map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(raw) => match raw.parse::<i64>() {
                Ok(v) if v >= 0 => v,
                _ => return HttpResponse::bad_request("invalid since"),
            },
            None => 0,
        };
        let limit: usize = match query.get("limit").map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(raw) => match raw.parse::<usize>() {
                Ok(v) if (1..=20).contains(&v) => v,
                _ => return HttpResponse::bad_request("invalid limit (1..20)"),
            },
            None => 10,
        };

        let Ok(entries) = fs::read_dir(&self.dir) else {
            return HttpResponse::empty(500);
        };
        let mut files: Vec<(String, SystemTime)> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if !patterns().report_file.is_match(name_str) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
            let secs = mtime
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            if since_unix > 0 && secs < since_unix {
                continue;
            }
            files.push((name_str.trim_end_matches(".json").to_owned(), mtime));
        }
        files.sort_by(|a, b| b.1.cmp(&a.1));
        const MAX_LIST_SCAN: usize = 200;
        files.truncate(MAX_LIST_SCAN);

        let mut resp = QueryBatchResponse {
            reports: Vec::with_capacity(limit),
            missing: Vec::new(),
        };
        for (receipt, _) in files {
            if resp.reports.len() >= limit {
                break;
            }
            let Some((rep, mtime)) = self.load_report(&receipt) else {
                continue;
            };
            if let Some(ref pf) = platform_filter {
                if rep.platform != *pf {
                    continue;
                }
            }
            let qr = build_query_report(receipt, mtime, rep, min_level, priority_only);
            if (!min_level.is_empty() || priority_only) && qr.events.is_empty() {
                continue;
            }
            resp.reports.push(qr);
        }
        HttpResponse::json(200, &resp)
    }

    fn load_public_tickets_unlocked(&self) -> PublicTicketFeed {
        let path = self.dir.join(PUBLIC_TICKETS_FILE);
        let Ok(raw) = fs::read(&path) else {
            return PublicTicketFeed::empty();
        };
        if raw.len() > 64 * 1024 {
            return PublicTicketFeed::empty();
        }
        match serde_json::from_slice::<PublicTicketFeed>(&raw) {
            Ok(mut feed) => {
                feed.version = 1;
                feed.limit = MAX_PUBLIC_TICKETS;
                feed.items.truncate(MAX_PUBLIC_TICKETS);
                feed
            }
            Err(_) => PublicTicketFeed::empty(),
        }
    }

    fn get_cached_public_tickets_bytes(&self) -> Vec<u8> {
        {
            let cache = self.tickets_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref bytes) = *cache {
                return bytes.clone();
            }
        }
        let _guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut cache = self.tickets_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref bytes) = *cache {
            return bytes.clone();
        }
        let feed = self.load_public_tickets_unlocked();
        let data = serde_json::to_vec(&feed).unwrap_or_else(|_| b"{}".to_vec());
        *cache = Some(data.clone());
        data
    }

    fn upsert_public_ticket(&self, ticket: PublicTicket) -> io::Result<usize> {
        let _guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut feed = self.load_public_tickets_unlocked();
        feed.items.retain(|existing| existing.id != ticket.id);
        feed.items.push(ticket);
        feed.items.sort_by(|a, b| {
            parse_rfc3339_utc(&b.updated_at)
                .cmp(&parse_rfc3339_utc(&a.updated_at))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| b.id.cmp(&a.id))
        });
        feed.items.truncate(MAX_PUBLIC_TICKETS);
        feed.version = 1;
        feed.limit = MAX_PUBLIC_TICKETS;
        feed.updated_at = OffsetDateTime::from(SystemTime::now())
            .format(&Rfc3339)
            .unwrap_or_default();
        let data = serde_json::to_vec(&feed)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        let tmp = self.dir.join(".public_tickets.json.tmp");
        let target = self.dir.join(PUBLIC_TICKETS_FILE);
        write_private_file(&tmp, &data)?;
        fs::rename(&tmp, &target)?;
        let mut cache = self.tickets_cache.lock().unwrap_or_else(|e| e.into_inner());
        *cache = Some(data);
        Ok(feed.items.len())
    }

    fn handle_tickets(&self, req: &HttpRequest, raw_query: &str) -> HttpResponse {
        if !raw_query.is_empty() {
            return HttpResponse::empty(404);
        }
        if req.method == "OPTIONS" {
            return HttpResponse::empty(204)
                .with_header("Access-Control-Allow-Origin", "*")
                .with_header("Access-Control-Allow-Methods", "GET, OPTIONS")
                .with_header("Access-Control-Max-Age", "86400");
        }
        if req.method == "GET" {
            let Some(_slot) = self.ticket_read_slots.try_acquire() else {
                return HttpResponse::empty(503);
            };
            let body = self.get_cached_public_tickets_bytes();
            let mut resp = HttpResponse::json_bytes(200, body);
            resp.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("Cache-Control"));
            return resp
                .with_header("Cache-Control", "public, max-age=30")
                .with_header("Access-Control-Allow-Origin", "*");
        }
        if req.method != "POST" {
            let allow = if self.ticket_write_tokens.is_empty() {
                "GET, OPTIONS"
            } else {
                "GET, POST, OPTIONS"
            };
            return HttpResponse::empty(405).with_header("Allow", allow);
        }
        if self.ticket_write_tokens.is_empty() {
            return HttpResponse::empty(405).with_header("Allow", "GET, OPTIONS");
        }
        let Some(_slot) = self.slots.try_acquire() else {
            return HttpResponse::empty(503);
        };
        if !self.authorize_ticket_write(req.header("authorization")) {
            let peer = self.resolve_peer_ip(req).unwrap_or(req.remote_ip);
            if !self.admit(peer, SystemTime::now()) {
                return HttpResponse::empty(429).with_header("Retry-After", "60");
            }
            return HttpResponse::empty(401)
                .with_header("WWW-Authenticate", r#"Bearer realm="piulink-tickets""#);
        }
        let content_type = req.header("content-type").unwrap_or("");
        let media = content_type.split(';').next().unwrap_or("").trim();
        let has_encoding = req
            .header("content-encoding")
            .is_some_and(|v| !v.trim().is_empty());
        if !media.eq_ignore_ascii_case("application/json") || has_encoding {
            return HttpResponse::empty(415);
        }
        if req.body_too_large || req.body.len() > MAX_TICKET_BODY {
            return HttpResponse::empty(413);
        }
        let mut de = serde_json::Deserializer::from_slice(&req.body);
        let input: PublicTicketInput = match PublicTicketInput::deserialize(&mut de) {
            Ok(d) => d,
            Err(_) => return HttpResponse::bad_request("malformed ticket json"),
        };
        if de.end().is_err() {
            return HttpResponse::bad_request("malformed ticket json");
        }
        let ticket = match input.into_sanitized(SystemTime::now()) {
            Ok(t) => t,
            Err(reason) => return HttpResponse::bad_request(reason),
        };
        let ticket_id = ticket.id;
        match self.upsert_public_ticket(ticket) {
            Ok(count) => HttpResponse::json(
                200,
                &PublicTicketUpsertResponse {
                    ok: true,
                    id: ticket_id,
                    count,
                    limit: MAX_PUBLIC_TICKETS,
                },
            ),
            Err(_) => HttpResponse::empty(503),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicTicketInput {
    id: u64,
    #[serde(default)]
    ticket_type: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    root_cause: String,
    #[serde(default)]
    resolution: String,
    #[serde(default)]
    evidence: String,
    #[serde(default)]
    log_receipt_id: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    github_issue_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PublicTicket {
    id: u64,
    ticket_type: String,
    title: String,
    summary: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    root_cause: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    resolution: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    evidence: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    log_receipt_id: String,
    status: String,
    created_at: String,
    updated_at: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    github_issue_url: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct PublicTicketFeed {
    version: u8,
    limit: usize,
    updated_at: String,
    items: Vec<PublicTicket>,
}

impl PublicTicketFeed {
    fn empty() -> Self {
        Self {
            version: 1,
            limit: MAX_PUBLIC_TICKETS,
            updated_at: String::new(),
            items: Vec::new(),
        }
    }
}

#[derive(Debug, Serialize)]
struct PublicTicketUpsertResponse {
    ok: bool,
    id: u64,
    count: usize,
    limit: usize,
}

fn sanitize_multiline_text(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut cleaned = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if ch == '\r' {
            continue;
        }
        if ch == '\n' || ch == '\t' || !ch.is_control() {
            cleaned.push(ch);
        }
    }
    let scrubbed = scrub_sensitive(&cleaned);
    scrubbed.trim().chars().take(max_chars).collect::<String>().trim().to_owned()
}

fn normalize_ticket_type(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "feature" | "feature_request" | "enhancement" => "feature_request",
        "escalate_human" | "escalation" | "needs_triage" | "needs-triage" => "escalate_human",
        _ => "bug",
    }
}

fn normalize_ticket_status(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "submitted" => "submitted",
        "resolved" => "resolved",
        "closed" => "closed",
        _ => "open",
    }
}

fn parse_ascii_u32(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse::<u32>().ok()
}

fn parse_rfc3339_utc(raw: &str) -> Option<OffsetDateTime> {
    let s = raw.trim();
    let b = s.as_bytes();
    if b.len() < 20 || b.len() > 35 {
        return None;
    }
    if b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let year = parse_ascii_u32(&b[0..4])? as i32;
    if !(1970..=9999).contains(&year) {
        return None;
    }
    let month_num = parse_ascii_u32(&b[5..7])? as u8;
    let day = parse_ascii_u32(&b[8..10])? as u8;
    let hour = parse_ascii_u32(&b[11..13])? as u8;
    let minute = parse_ascii_u32(&b[14..16])? as u8;
    let second = parse_ascii_u32(&b[17..19])? as u8;

    let mut idx = 19usize;
    let mut nano = 0u32;
    if idx < b.len() && b[idx] == b'.' {
        idx += 1;
        let frac_start = idx;
        while idx < b.len() && b[idx].is_ascii_digit() {
            idx += 1;
        }
        let frac_len = idx - frac_start;
        if frac_len == 0 || frac_len > 9 {
            return None;
        }
        let frac_val = parse_ascii_u32(&b[frac_start..idx])?;
        nano = frac_val * 10u32.pow((9 - frac_len) as u32);
    }

    let tz = &b[idx..];
    let offset = if tz == b"Z" || tz == b"z" {
        time::UtcOffset::UTC
    } else if tz.len() == 6 && matches!(tz[0], b'+' | b'-') && tz[3] == b':' {
        let sign: i8 = if tz[0] == b'-' { -1 } else { 1 };
        let tz_h = parse_ascii_u32(&tz[1..3])?;
        let tz_m = parse_ascii_u32(&tz[4..6])?;
        if tz_h > 23 || tz_m > 59 {
            return None;
        }
        time::UtcOffset::from_hms(sign * (tz_h as i8), sign * (tz_m as i8), 0).ok()?
    } else {
        return None;
    };

    let month = time::Month::try_from(month_num).ok()?;
    let date = time::Date::from_calendar_date(year, month, day).ok()?;
    let tm = time::Time::from_hms_nano(hour, minute, second, nano).ok()?;
    Some(
        time::PrimitiveDateTime::new(date, tm)
            .assume_offset(offset)
            .to_offset(time::UtcOffset::UTC),
    )
}

fn normalize_rfc3339(raw: &str, fallback: &str) -> String {
    match parse_rfc3339_utc(raw).and_then(|dt| dt.format(&Rfc3339).ok()) {
        Some(normalized) => normalized,
        None => fallback.to_owned(),
    }
}

fn sanitize_github_issue_url(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(rest) = trimmed.strip_prefix(ALLOWED_GITHUB_ISSUE_PREFIX) else {
        return String::new();
    };
    if !rest.is_empty()
        && rest.len() <= 10
        && !rest.starts_with('0')
        && rest.bytes().all(|b| b.is_ascii_digit())
    {
        trimmed.to_owned()
    } else {
        String::new()
    }
}

impl PublicTicketInput {
    fn into_sanitized(self, now: SystemTime) -> Result<PublicTicket, &'static str> {
        if self.id == 0 {
            return Err("invalid ticket id");
        }
        let now_str = OffsetDateTime::from(now)
            .format(&Rfc3339)
            .unwrap_or_default();
        let summary = sanitize_multiline_text(&self.summary, 600);
        if summary.is_empty() {
            return Err("empty ticket summary");
        }
        let title_raw = if self.title.trim().is_empty() {
            summary.lines().next().unwrap_or(&summary).to_owned()
        } else {
            self.title
        };
        let title = sanitize_detail(&title_raw).chars().take(120).collect::<String>().trim().to_owned();
        if title.is_empty() {
            return Err("empty ticket title");
        }
        let receipt: String = self
            .log_receipt_id
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(32)
            .collect();
        let github_issue_url = sanitize_github_issue_url(&self.github_issue_url);
        let created_at = normalize_rfc3339(&self.created_at, &now_str);
        let updated_at = normalize_rfc3339(&self.updated_at, &created_at);
        Ok(PublicTicket {
            id: self.id,
            ticket_type: normalize_ticket_type(&self.ticket_type).to_owned(),
            title,
            summary,
            root_cause: sanitize_multiline_text(&self.root_cause, 400),
            resolution: sanitize_multiline_text(&self.resolution, 400),
            evidence: sanitize_multiline_text(&self.evidence, 800),
            log_receipt_id: receipt,
            status: normalize_ticket_status(&self.status).to_owned(),
            created_at,
            updated_at,
            github_issue_url,
        })
    }
}

fn parse_query(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(k), percent_decode(v));
    }
    map
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                    if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                        out.push(val);
                        i += 3;
                        continue;
                    }
                }
                out.push(b'%');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

struct HttpRequest {
    method: String,
    target: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
    body_too_large: bool,
    remote_ip: IpAddr,
}

impl HttpRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_ascii_lowercase()).map(|s| s.as_str())
    }
}

struct HttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn base(status: u16) -> Self {
        Self {
            status,
            headers: vec![
                ("Cache-Control".to_owned(), "no-store".to_owned()),
                ("X-Content-Type-Options".to_owned(), "nosniff".to_owned()),
            ],
            body: Vec::new(),
        }
    }

    fn empty(status: u16) -> Self {
        Self::base(status)
    }

    fn with_header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.to_owned(), v.to_owned()));
        self
    }

    fn text(status: u16, text: String) -> Self {
        let mut resp = Self::base(status);
        resp.headers
            .push(("Content-Type".to_owned(), "text/plain; charset=utf-8".to_owned()));
        resp.body = text.into_bytes();
        resp
    }

    fn bad_request(reason: &str) -> Self {
        Self::text(400, format!("invalid_payload: {reason}"))
    }

    fn json<T: Serialize>(status: u16, value: &T) -> Self {
        Self::json_bytes(status, serde_json::to_vec(value).unwrap_or_default())
    }

    fn json_bytes(status: u16, body: Vec<u8>) -> Self {
        let mut resp = Self::base(status);
        resp.headers.push((
            "Content-Type".to_owned(),
            "application/json; charset=utf-8".to_owned(),
        ));
        resp.body = body;
        resp
    }

    fn write_to<W: Write>(&self, w: &mut W) -> io::Result<()> {
        let reason = match self.status {
            200 => "OK",
            201 => "Created",
            204 => "No Content",
            400 => "Bad Request",
            401 => "Unauthorized",
            404 => "Not Found",
            405 => "Method Not Allowed",
            413 => "Payload Too Large",
            415 => "Unsupported Media Type",
            429 => "Too Many Requests",
            500 => "Internal Server Error",
            503 => "Service Unavailable",
            _ => "OK",
        };
        write!(w, "HTTP/1.1 {} {}\r\n", self.status, reason)?;
        for (k, v) in &self.headers {
            write!(w, "{k}: {v}\r\n")?;
        }
        write!(w, "Content-Length: {}\r\nConnection: close\r\n\r\n", self.body.len())?;
        w.write_all(&self.body)?;
        w.flush()
    }
}

fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> io::Result<Option<String>> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match reader.read(&mut byte)? {
            0 => {
                if buf.is_empty() {
                    return Ok(None);
                }
                break;
            }
            _ => {
                buf.push(byte[0]);
                if byte[0] == b'\n' {
                    break;
                }
                if buf.len() > max_bytes {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "http line too long",
                    ));
                }
            }
        }
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid utf8 in http header"))
}

fn read_http_request<R: Read>(stream: R, remote_ip: IpAddr) -> io::Result<Option<HttpRequest>> {
    let mut reader = BufReader::new(stream);
    let Some(request_line) = read_bounded_line(&mut reader, 4096)? else {
        return Ok(None);
    };
    let mut parts = request_line.trim_end_matches(['\r', '\n']).split_whitespace();
    let Some(method) = parts.next() else {
        return Ok(None);
    };
    let Some(target) = parts.next() else {
        return Ok(None);
    };

    let mut headers = HashMap::new();
    let mut total_hdr_bytes = request_line.len();
    loop {
        let Some(line) = read_bounded_line(&mut reader, 4096)? else {
            break;
        };
        if line == "\r\n" || line == "\n" {
            break;
        }
        total_hdr_bytes += line.len();
        if total_hdr_bytes > 4096 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "headers too large"));
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }

    let mut body = Vec::new();
    let mut body_too_large = false;
    let is_chunked = headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    if is_chunked {
        loop {
            let Some(size_line) = read_bounded_line(&mut reader, 128)? else {
                break;
            };
            let size_hex = size_line.split(';').next().unwrap_or("").trim();
            let chunk_len = usize::from_str_radix(size_hex, 16)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad chunk size"))?;
            if chunk_len == 0 {
                let _ = read_bounded_line(&mut reader, 256);
                break;
            }
            if body.len().saturating_add(chunk_len) > MAX_BODY {
                body_too_large = true;
                break;
            }
            let mut chunk = vec![0u8; chunk_len];
            reader.read_exact(&mut chunk)?;
            body.extend_from_slice(&chunk);
            let mut crlf = [0u8; 2];
            reader.read_exact(&mut crlf)?;
            if crlf != *b"\r\n" {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "missing CRLF after chunk",
                ));
            }
        }
    } else if let Some(cl_raw) = headers.get("content-length") {
        let cl: usize = cl_raw
            .trim()
            .parse()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad content-length"))?;
        if cl > MAX_BODY {
            body_too_large = true;
        } else if cl > 0 {
            body.resize(cl, 0);
            reader.read_exact(&mut body)?;
        }
    }

    Ok(Some(HttpRequest {
        method: method.to_owned(),
        target: target.to_owned(),
        headers,
        body,
        body_too_large,
        remote_ip,
    }))
}

#[cfg(unix)]
fn run_unix_daemon() {
    use std::os::unix::fs::FileTypeExt;
    use std::os::unix::io::FromRawFd;
    use std::os::unix::net::UnixListener;

    let listen_fds = std::env::var("LISTEN_FDS").unwrap_or_default();
    let listen_pid = std::env::var("LISTEN_PID").unwrap_or_default();
    if listen_fds != "1" || listen_pid != std::process::id().to_string() {
        eprintln!("systemd socket required");
        std::process::exit(1);
    }
    let dir = std::env::var("STATE_DIRECTORY").unwrap_or_default();
    if dir.is_empty() {
        eprintln!("STATE_DIRECTORY required");
        std::process::exit(1);
    }
    let fd_probe = std::mem::ManuallyDrop::new(unsafe { fs::File::from_raw_fd(3) });
    if !fd_probe
        .metadata()
        .map(|m| m.file_type().is_socket())
        .unwrap_or(false)
    {
        eprintln!("systemd fd 3 is not a socket");
        std::process::exit(1);
    }
    let listener = unsafe { UnixListener::from_raw_fd(3) };
    let collector = Arc::new(
        Collector::new(
            PathBuf::from(dir),
            MAX_CONCURRENCY,
            load_read_tokens_from_env(),
        )
        .with_ticket_write_tokens(load_ticket_write_tokens_from_env())
        .with_trusted_proxies(load_trusted_proxies_from_env()),
    );
    if let Err(err) = collector.prune(SystemTime::now()) {
        eprintln!("initial prune failed: {err}");
        std::process::exit(1);
    }

    let bg = Arc::clone(&collector);
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(3600));
        if bg.prune(SystemTime::now()).is_err() {
            eprintln!("report cleanup failed");
        }
    });

    let active_workers = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    for incoming in listener.incoming() {
        let Ok(mut stream) = incoming else {
            continue;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(8)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(12)));
        // Bound spawned worker threads to stay well below systemd TasksMax=32
        // and never panic on thread creation failure.
        let prev = active_workers.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if prev >= MAX_CONCURRENCY * 2 {
            active_workers.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            let _ = HttpResponse::empty(503).write_to(&mut stream);
            continue;
        }
        let svc = Arc::clone(&collector);
        let workers = Arc::clone(&active_workers);
        let spawn_res = std::thread::Builder::new().spawn(move || {
            struct WorkerGuard(Arc<std::sync::atomic::AtomicUsize>);
            impl Drop for WorkerGuard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
                }
            }
            let _guard = WorkerGuard(workers);
            let Ok(mut write_half) = stream.try_clone() else {
                return;
            };
            match read_http_request(stream, IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)) {
                Ok(Some(req)) => {
                    let resp = svc.handle_request(&req);
                    let _ = resp.write_to(&mut write_half);
                }
                Ok(None) => {}
                Err(_) => {
                    let _ = HttpResponse::bad_request("malformed request").write_to(&mut write_half);
                }
            }
        });
        if spawn_res.is_err() {
            active_workers.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        }
    }
}

fn main() {
    #[cfg(unix)]
    {
        run_unix_daemon();
    }
    #[cfg(not(unix))]
    {
        eprintln!("piulink-diagnostics server runs as a Linux systemd Unix-socket daemon.");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    const SAMPLE: &str = r#"{"schema":1,"platform":"android","version":"0.3.193","events":[{"time":1770000000,"code":"crash.exception","symbol":"java.lang.RuntimeException"}]}"#;

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "piulink-diag-rust-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn send(c: &Collector, method: &str, target: &str, media: &str, body: &str) -> (u16, String) {
        let mut headers = HashMap::new();
        headers.insert("x-piulink-peer".to_owned(), "192.0.2.5".to_owned());
        if !media.is_empty() {
            headers.insert("content-type".to_owned(), media.to_owned());
        }
        let req = HttpRequest {
            method: method.to_owned(),
            target: target.to_owned(),
            headers,
            body: body.as_bytes().to_vec(),
            body_too_large: body.len() > MAX_BODY,
            remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        };
        let resp = c.handle_request(&req);
        (resp.status, String::from_utf8_lossy(&resp.body).into_owned())
    }

    #[test]
    fn contract_and_validation() {
        let oversized = format!("{}{SAMPLE}", " ".repeat(MAX_BODY));
        let cases = [
            ("POST", ROUTE_PATH, "application/json", SAMPLE.to_owned(), 201),
            ("GET", ROUTE_PATH, "", String::new(), 405),
            ("POST", "/piulink/v1/diagnostics?debug=1", "application/json", SAMPLE.to_owned(), 404),
            ("POST", "/piulink/v1/diagnostics/id", "application/json", SAMPLE.to_owned(), 404),
            ("POST", ROUTE_PATH, "multipart/form-data", SAMPLE.to_owned(), 415),
            ("POST", ROUTE_PATH, "application/json", format!("{SAMPLE}{SAMPLE}"), 400),
            ("POST", ROUTE_PATH, "application/json", SAMPLE.replace("java.lang.RuntimeException", "https://private"), 400),
            ("POST", ROUTE_PATH, "application/json", SAMPLE.replace("\"symbol\":", "\"message\":"), 400),
            ("POST", ROUTE_PATH, "application/json", SAMPLE.replace("crash.exception", "other.unknown"), 400),
            ("POST", ROUTE_PATH, "application/json", oversized, 413),
        ];
        for (method, route, media, body, want) in cases {
            let dir = temp_dir("contract");
            let c = Collector::new(dir.clone(), 1, vec![]);
            let (status, id) = send(&c, method, route, media, &body);
            assert_eq!(status, want, "{method} {route}: got {status} ({id})");
            let reports: Vec<_> = fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .filter(|e| {
                    e.file_name()
                        .to_str()
                        .is_some_and(|n| patterns().report_file.is_match(n))
                })
                .collect();
            if want == 201 {
                assert_eq!(reports.len(), 1);
                assert_eq!(reports[0].file_name().to_str().unwrap(), format!("{id}.json"));
            } else {
                assert!(reports.is_empty());
            }
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn detail_scrubbing_and_query_summary() {
        let dir = temp_dir("detail");
        let token = "test-read-token-0123456789abcdef";
        let c = Collector::new(dir.clone(), 2, vec![token.to_owned()]);
        let payload = r#"{"schema":1,"platform":"windows-client","version":"0.2.320","description":"connect failed to 192.168.1.50:48989 token=secret123","events":[{"time":1770000010,"code":"diag.snapshot","level":"info","detail":"net=wifi hosts=2 last_err=player_exit_1"},{"time":1770000011,"code":"connect.stream","level":"error","reason":"codec","symbol":"player_exit_1","detail":"D3D11 init failed at C:\\Users\\Alice\\app.log via https://example.com/invite?k=1 from 10.0.0.8:48989"}]}"#;
        let (status, id) = send(&c, "POST", ROUTE_PATH, "application/json", payload);
        assert_eq!(status, 201, "upload failed: {id}");

        let mut headers = HashMap::new();
        headers.insert("authorization".to_owned(), format!("Bearer {token}"));
        let req = HttpRequest {
            method: "GET".to_owned(),
            target: format!("{ROUTE_PATH}/{id}?priority_only=1"),
            headers,
            body: Vec::new(),
            body_too_large: false,
            remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        };
        let resp = c.handle_request(&req);
        assert_eq!(resp.status, 200);
        let qr: QueryReport = serde_json::from_slice(&resp.body).unwrap();
        assert!(!qr.description.as_deref().unwrap_or("").contains("192.168.1.50"));
        assert!(!qr.description.as_deref().unwrap_or("").contains("secret123"));
        assert!(qr.summary.has_detail);
        assert!(qr.summary.top_error.as_deref().unwrap_or("").contains("reason=codec"));
        assert_eq!(qr.events.len(), 2);
        for ev in &qr.events {
            let d = ev.detail.as_deref().unwrap_or("");
            assert!(!d.contains("Alice") && !d.contains("10.0.0.8") && !d.contains("example.com"));
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compatibility_and_rate_limits() {
        let dir = temp_dir("compat");
        let c = Collector::new(dir.clone(), 2, vec![]);
        let body = r#"{"schema":1,"platform":"harmony","version":"v0.1.25-beta.1","events":[{"time":1770000000,"code":"connect.p2p","level":"ERR","reason":"nat","detail":"ice check failed"}]}"#;
        let (st, _) = send(&c, "POST", ROUTE_PATH, "application/json", body);
        assert_eq!(st, 201);

        let now = SystemTime::now();
        for i in 0..7 {
            let ip: IpAddr = format!("2001:db8::{}", i + 1).parse().unwrap();
            assert_eq!(c.admit(ip, now), i < 6);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_payload_without_detail_and_read_auth() {
        let dir = temp_dir("legacy");
        let token = "legacy-read-token-0123456789abcdef";
        let c = Collector::new(dir.clone(), 2, vec![token.to_owned()]);

        // Anonymous GET returns 401 when read auth is configured.
        let (anon_status, _) = send(&c, "GET", ROUTE_PATH, "", "");
        assert_eq!(anon_status, 401);

        // Legacy schema=1 payload without detail or level.
        let (status, id) = send(&c, "POST", ROUTE_PATH, "application/json", SAMPLE);
        assert_eq!(status, 201, "legacy upload failed: {id}");

        let mut headers = HashMap::new();
        headers.insert("authorization".to_owned(), format!("Bearer {token}"));
        let req = HttpRequest {
            method: "GET".to_owned(),
            target: format!("{ROUTE_PATH}/{id}"),
            headers,
            body: Vec::new(),
            body_too_large: false,
            remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        };
        let resp = c.handle_request(&req);
        assert_eq!(resp.status, 200);
        let qr: QueryReport = serde_json::from_slice(&resp.body).unwrap();
        assert_eq!(qr.schema, 1);
        assert!(!qr.summary.has_detail);
        assert!(qr.summary.has_crash);
        assert_eq!(qr.summary.error_count, 1);
        assert_eq!(qr.summary.highest_level, "error");
        assert_eq!(qr.events.len(), 1);
        assert!(qr.events[0].detail.is_none());
        assert_eq!(qr.events[0].level.as_deref(), Some("error"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn usage_budget_persistence_and_rollover() {
        let dir = temp_dir("usage");
        let c = Collector::new(dir.clone(), 2, vec![]);
        let day1 = UNIX_EPOCH + Duration::from_secs(1_770_000_000); // 2026-02-02
        let day2 = day1 + Duration::from_secs(86_400); // 2026-02-03 (same month)
        let next_month = day1 + Duration::from_secs(30 * 86_400); // 2026-03-04

        assert!(c.reserve(day1, 2048).unwrap());
        assert!(c.reserve(day1, 512).unwrap()); // clamped to 1024

        let raw: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join(".upload-budget")).unwrap()).unwrap();
        let (d1, m1) = utc_day_month(day1);
        assert_eq!(raw["Day"], d1);
        assert_eq!(raw["Month"], m1);
        assert_eq!(raw["Today"], 3072);
        assert_eq!(raw["ThisMonth"], 3072);

        // Next day in same month resets Today but keeps ThisMonth.
        assert!(c.reserve(day2, 2048).unwrap());
        let raw2: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join(".upload-budget")).unwrap()).unwrap();
        let (d2, m2) = utc_day_month(day2);
        assert_eq!(raw2["Day"], d2);
        assert_eq!(raw2["Month"], m2);
        assert_eq!(raw2["Today"], 2048);
        assert_eq!(raw2["ThisMonth"], 5120);

        // Next month resets both Today and ThisMonth.
        assert!(c.reserve(next_month, 1024).unwrap());
        let raw3: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join(".upload-budget")).unwrap()).unwrap();
        assert_eq!(raw3["Today"], 1024);
        assert_eq!(raw3["ThisMonth"], 1024);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn untrusted_peer_ignores_spoofed_header_on_auth_failure_and_post() {
        let dir = temp_dir("untrusted-peer");
        let token = "secret-read-token-0123456789abcdef";
        let c = Collector::new(dir.clone(), 2, vec![token.to_owned()]);
        let attacker_ip: IpAddr = "198.51.100.20".parse().unwrap();
        let victim_ip: IpAddr = "203.0.113.55".parse().unwrap();

        // Attacker connects directly (non-loopback, not a trusted proxy) and rotates
        // spoofed X-PiuLink-Peer headers on failing auth requests. All 6 failures must
        // charge attacker_ip, so the 7th returns 429 and victim_ip stays unaffected.
        for i in 0..7 {
            let mut headers = HashMap::new();
            let spoofed = if i == 0 {
                victim_ip.to_string()
            } else {
                format!("203.0.113.{}", 60 + i)
            };
            headers.insert("x-piulink-peer".to_owned(), spoofed);
            headers.insert("authorization".to_owned(), "Bearer wrong".to_owned());
            let req = HttpRequest {
                method: "GET".to_owned(),
                target: ROUTE_PATH.to_owned(),
                headers,
                body: Vec::new(),
                body_too_large: false,
                remote_ip: attacker_ip,
            };
            let resp = c.handle_request(&req);
            assert_eq!(resp.status, if i < 6 { 401 } else { 429 });
        }

        // Victim IP behind loopback proxy must NOT have been polluted by attacker's spoofed header.
        let mut victim_headers = HashMap::new();
        victim_headers.insert("x-piulink-peer".to_owned(), victim_ip.to_string());
        victim_headers.insert("content-type".to_owned(), "application/json".to_owned());
        let victim_req = HttpRequest {
            method: "POST".to_owned(),
            target: ROUTE_PATH.to_owned(),
            headers: victim_headers,
            body: SAMPLE.as_bytes().to_vec(),
            body_too_large: false,
            remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        };
        assert_eq!(c.handle_request(&victim_req).status, 201);

        // Attacker POST directly without X-PiuLink-Peer is already rate-limited (429), not 400.
        let mut post_headers = HashMap::new();
        post_headers.insert("content-type".to_owned(), "application/json".to_owned());
        let attacker_post = HttpRequest {
            method: "POST".to_owned(),
            target: ROUTE_PATH.to_owned(),
            headers: post_headers,
            body: SAMPLE.as_bytes().to_vec(),
            body_too_large: false,
            remote_ip: attacker_ip,
        };
        assert_eq!(c.handle_request(&attacker_post).status, 429);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn trusted_loopback_and_configured_proxy_honor_peer_header() {
        let dir = temp_dir("trusted-proxy");
        let token = "proxy-read-token-0123456789abcdef";
        let proxy_ip: IpAddr = "10.0.0.2".parse().unwrap();
        let c = Collector::new(dir.clone(), 2, vec![token.to_owned()])
            .with_trusted_proxies([proxy_ip]);

        // IPv6 loopback (::1) trusts X-PiuLink-Peer and isolates buckets per real client.
        let client_a = "192.0.2.10";
        let client_b = "192.0.2.11";
        for i in 0..7 {
            let mut headers = HashMap::new();
            headers.insert("x-piulink-peer".to_owned(), client_a.to_owned());
            let req = HttpRequest {
                method: "GET".to_owned(),
                target: ROUTE_PATH.to_owned(),
                headers,
                body: Vec::new(),
                body_too_large: false,
                remote_ip: IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
            };
            assert_eq!(c.handle_request(&req).status, if i < 6 { 401 } else { 429 });
        }

        // Configured trusted proxy honors X-PiuLink-Peer for client_b without colliding with client_a.
        let mut headers = HashMap::new();
        headers.insert("x-piulink-peer".to_owned(), client_b.to_owned());
        headers.insert("content-type".to_owned(), "application/json".to_owned());
        let req = HttpRequest {
            method: "POST".to_owned(),
            target: ROUTE_PATH.to_owned(),
            headers,
            body: SAMPLE.as_bytes().to_vec(),
            body_too_large: false,
            remote_ip: proxy_ip,
        };
        assert_eq!(c.handle_request(&req).status, 201);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn budget_constants_and_expanded_redaction() {
        assert_eq!(DAILY_BYTES, 8 * 1024 * 1024);
        assert_eq!(MONTHLY_BYTES, 64 * 1024 * 1024);

        let json = r#"{"token": "abc123", "access_token": "xyz\"456", "cookie": "sid=999", "session": "sess-1"}"#;
        let scrubbed_json = scrub_sensitive(json);
        assert!(!scrubbed_json.contains("abc123"));
        assert!(!scrubbed_json.contains("xyz"));
        assert!(!scrubbed_json.contains("sid=999"));
        assert!(!scrubbed_json.contains("sess-1"));
        assert_eq!(
            scrubbed_json,
            r#"{"token": "[redacted]", "access_token": "[redacted]", "cookie": "[redacted]", "session": "[redacted]"}"#
        );

        let email_and_paths = "contact alice.smith+test@example.com /root/.ssh/id_rsa /data/user/0/org.piulink/files/a.bin /storage/emulated/0/Download/b.bin";
        let scrubbed = scrub_sensitive(email_and_paths);
        assert!(!scrubbed.contains("alice.smith+test@example.com"));
        assert!(scrubbed.contains("[email]"));
        assert!(!scrubbed.contains("/root/"));
        assert!(!scrubbed.contains("/data/user/"));
        assert!(!scrubbed.contains("/storage/emulated/"));
        assert_eq!(scrubbed, "contact [email] [path] [path] [path]");
    }

    #[test]
    fn redacts_extended_secrets_preserves_versions_and_rejects_bad_chunk_crlf() {
        let secret_line = "x-meshauth=topsecret99 ticket=tk_123 proof=pr_abc private_key=pk_999";
        let scrubbed = scrub_sensitive(secret_line);
        assert!(!scrubbed.contains("topsecret99"));
        assert!(!scrubbed.contains("tk_123"));
        assert!(!scrubbed.contains("pr_abc"));
        assert!(!scrubbed.contains("pk_999"));

        let ver_and_ip = "version=1.2.3.4 build 10.0.19045.100 peer 192.168.1.42 bad 999.1.2.3";
        let scrubbed_ip = scrub_sensitive(ver_and_ip);
        assert!(scrubbed_ip.contains("1.2.3.4"));
        assert!(scrubbed_ip.contains("10.0.19045.100"));
        assert!(!scrubbed_ip.contains("192.168.1.42"));
        assert!(scrubbed_ip.contains("[ip]"));
        assert!(scrubbed_ip.contains("999.1.2.3"));

        let bad_chunk = b"POST /piulink/v1/diagnostics HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabcXX0\r\n\r\n";
        let err = read_http_request(&bad_chunk[..], IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)).err();
        assert!(err.is_some());
    }

    #[test]
    fn redacts_cjk_adjacent_urls_ips_kv_ipv6_camel_secrets_pem_and_spaced_paths() {
        let mixed = concat!(
            "邀请链接https://piulink.atipiu.org:8443/piulink/join#roomA.hostB.keyC.secretD.extraE ",
            "无协议片段#room1111.host2222.key3333.sec4444.ext5555 ",
            "公网地址203.0.113.88连不上 ",
            "直连peer=[2408:8207:1a2b:3c4d::99]:54321失败 ",
            "票据ticket=tkt_888 租约leaseId=lease_777 ",
            "currentPassword=my_pass_123 serverCert: MIIDCert999 privateKey=priv_key_abc ",
            r#"{"currentPassword":"json_pw","privateKey":"json_pk","serverCert":"json_cert","leaseId":"lease_json"} "#,
            r"C:\Users\John Doe\AppData\Local\PiuLink\id_rsa ",
            "\"C:\\Users\\Jane Middle Doe\\Desktop\\my secret.txt\" ",
            "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC\n-----END PRIVATE KEY-----"
        );
        let scrubbed = scrub_sensitive(mixed);
        for forbidden in [
            "piulink.atipiu.org",
            "roomA",
            "secretD",
            "extraE",
            "room1111",
            "sec4444",
            "ext5555",
            "203.0.113.88",
            "2408:8207",
            "3c4d::99",
            "54321",
            "tkt_888",
            "lease_777",
            "my_pass_123",
            "MIIDCert999",
            "priv_key_abc",
            "json_pw",
            "json_pk",
            "json_cert",
            "lease_json",
            "John Doe",
            "Doe\\AppData",
            "id_rsa",
            "Jane Middle Doe",
            "my secret.txt",
            "BEGIN PRIVATE KEY",
            "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC",
        ] {
            assert!(
                !scrubbed.contains(forbidden),
                "scrub_sensitive leaked {forbidden:?} in: {scrubbed}"
            );
        }
        assert!(scrubbed.contains("邀请链接[url]"));
        assert!(scrubbed.contains("公网地址[ip]连不上"));
        assert!(scrubbed.contains("直连peer=[ip]失败"));
    }

    #[test]
    fn authenticated_correlation_survives_restart_and_pruning() {
        let dir = temp_dir("correlation");
        let token = "synthetic-read-only";
        let make = || Collector::new(dir.clone(), 2, vec![token.to_string()]);
        let c = make();
        let (code, id) = send(&c, "POST", ROUTE_PATH, "application/json", SAMPLE);
        assert_eq!(code, 201);
        let host = SAMPLE.replace("android", "windows-host").replace(
            "\"events\":", &format!("\"description\":\"joint-upload correlation={id} client=android\",\"events\":"));
        let (code, host_id) = send(&c, "POST", ROUTE_PATH, "application/json", &host);
        assert_eq!(code, 201);
        let mut unrelated: Report = serde_json::from_str(&host).unwrap();
        unrelated.platform = "windows-client".into();
        c.save(&unrelated).unwrap();
        let get = |c: &Collector, correlation: &str, authorized: bool| {
            let mut headers = HashMap::new();
            if authorized {
                headers.insert("authorization".to_owned(), format!("Bearer {token}"));
            }
            c.handle_request(&HttpRequest {
                method: "GET".into(), target: format!("{ROUTE_PATH}?correlation={correlation}"),
                headers, body: vec![], body_too_large: false, remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            })
        };
        assert_eq!(get(&c, &id, false).status, 401);
        assert_eq!(get(&c, "malformed", true).status, 400);
        let restarted = make();
        restarted.prune(SystemTime::now()).unwrap();
        for collector in [&c, &restarted] {
            let response = get(collector, &id, true);
            assert_eq!(response.status, 200);
            let v: serde_json::Value = serde_json::from_slice(&response.body).unwrap();
            let reports = v["reports"].as_array().unwrap();
            assert_eq!(reports.len(), 2);
            assert_eq!(reports[0]["receipt"], id);
            assert_eq!(reports[1]["receipt"], host_id);
        }
        restarted.prune(SystemTime::now() + Duration::from_secs(RETENTION_SECS + 10)).unwrap();
        assert_eq!(get(&restarted, &id, true).status, 404);
        assert!(restarted.state.lock().unwrap().joint_clients.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn accepts_host_joint_upload_events_and_preserves_health_in_priority_query() {
        let raw = r#"{
            "schema": 1,
            "platform": "windows-host",
            "version": "0.7.7",
            "description": "joint-upload correlation=0123456789abcdef0123 client=windows-client",
            "events": [
                {"time": 1766000000, "code": "diag.snapshot", "level": "info", "detail": "joint_upload correlation=0123456789abcdef0123"},
                {"time": 1766000000, "code": "host.health", "level": "info", "detail": "arch=x86_64 engine=ready display=ready"},
                {"time": 1766000001, "code": "host.log", "level": "info", "detail": "Video encoder selected: nvenc"},
                {"time": 1766000002, "code": "host.crash", "detail": "service panic recovered"}
            ]
        }"#;
        let mut report: Report = serde_json::from_str(raw).expect("valid report json");
        report.normalize_and_validate().expect("host.health/host.log/host.crash should validate");

        let query = build_query_report(
            "0123456789abcdef0123".to_owned(),
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_766_000_000),
            report,
            "",
            true,
        );
        assert!(query.summary.has_crash);
        assert_eq!(query.summary.error_count, 1);
        let codes: Vec<&str> = query.events.iter().map(|e| e.code.as_str()).collect();
        assert!(codes.contains(&"diag.snapshot"));
        assert!(codes.contains(&"host.health"));
        assert!(codes.contains(&"host.crash"));
        assert!(!codes.contains(&"host.log"));
    }

    #[test]
    fn public_tickets_upsert_dedup_and_caps_to_latest_10() {
        let dir = temp_dir("tickets");
        let c = Collector::new(dir.clone(), 4, vec!["read-only-token".to_owned()])
            .with_ticket_write_tokens(vec!["ticket-write-token".to_owned()]);

        // Empty GET returns 200 with 0 items and CORS header
        let empty_resp = c.handle_request(&HttpRequest {
            method: "GET".to_owned(),
            target: TICKETS_ROUTE_PATH.to_owned(),
            headers: HashMap::new(),
            body: Vec::new(),
            body_too_large: false,
            remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        });
        assert_eq!(empty_resp.status, 200);
        let feed: PublicTicketFeed = serde_json::from_slice(&empty_resp.body).unwrap();
        assert_eq!(feed.limit, 10);
        assert!(feed.items.is_empty());

        // Unauthorized POST returns 401
        let unauth = c.handle_request(&HttpRequest {
            method: "POST".to_owned(),
            target: TICKETS_ROUTE_PATH.to_owned(),
            headers: HashMap::from([("content-type".to_owned(), "application/json".to_owned())]),
            body: br#"{"id":1,"summary":"test"}"#.to_vec(),
            body_too_large: false,
            remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        });
        assert_eq!(unauth.status, 401);

        // Read-only diagnostics token must NOT be allowed to write tickets (least privilege)
        let wrong_scope = c.handle_request(&HttpRequest {
            method: "POST".to_owned(),
            target: TICKETS_ROUTE_PATH.to_owned(),
            headers: HashMap::from([
                ("content-type".to_owned(), "application/json".to_owned()),
                ("authorization".to_owned(), "Bearer read-only-token".to_owned()),
            ]),
            body: br#"{"id":1,"summary":"test"}"#.to_vec(),
            body_too_large: false,
            remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        });
        assert_eq!(wrong_scope.status, 401);

        // Ticket write token must NOT be allowed to read diagnostics
        let wrong_read = c.handle_request(&HttpRequest {
            method: "GET".to_owned(),
            target: ROUTE_PATH.to_owned(),
            headers: HashMap::from([
                ("authorization".to_owned(), "Bearer ticket-write-token".to_owned()),
            ]),
            body: Vec::new(),
            body_too_large: false,
            remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        });
        assert_eq!(wrong_read.status, 401);

        // Push 12 tickets -> only latest 10 retained, sorted newest first
        for i in 1u64..=12 {
            let body = format!(
                r#"{{"id":{i},"ticket_type":"bug","title":"Issue {i}","summary":"Summary {i} from 192.168.1.{i}","created_at":"2026-12-28T10:{i:02}:00Z","updated_at":"2026-12-28T10:{i:02}:00Z"}}"#
            );
            let resp = c.handle_request(&HttpRequest {
                method: "POST".to_owned(),
                target: TICKETS_ROUTE_PATH.to_owned(),
                headers: HashMap::from([
                    ("content-type".to_owned(), "application/json".to_owned()),
                    ("authorization".to_owned(), "Bearer ticket-write-token".to_owned()),
                ]),
                body: body.into_bytes(),
                body_too_large: false,
                remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            });
            assert_eq!(resp.status, 200);
        }

        let got = c.handle_request(&HttpRequest {
            method: "GET".to_owned(),
            target: TICKETS_ROUTE_PATH.to_owned(),
            headers: HashMap::new(),
            body: Vec::new(),
            body_too_large: false,
            remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        });
        assert_eq!(got.status, 200);
        let feed: PublicTicketFeed = serde_json::from_slice(&got.body).unwrap();
        assert_eq!(feed.items.len(), 10);
        assert_eq!(feed.items[0].id, 12);
        assert_eq!(feed.items[9].id, 3);
        assert!(!feed.items[0].summary.contains("192.168.1.12"));
        assert!(feed.items[0].summary.contains("[ip]"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn public_tickets_cache_isolation_cors_allow_rfc3339_and_issue_url() {
        let dir = temp_dir("tickets-hardening");
        let c = Collector::new(dir.clone(), 1, vec![])
            .with_ticket_write_tokens(vec!["write-tok".to_owned()]);

        // OPTIONS only exposes GET, OPTIONS (no POST, no Authorization)
        let opts = c.handle_request(&HttpRequest {
            method: "OPTIONS".to_owned(),
            target: TICKETS_ROUTE_PATH.to_owned(),
            headers: HashMap::new(),
            body: Vec::new(),
            body_too_large: false,
            remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        });
        assert_eq!(opts.status, 204);
        assert!(opts.headers.iter().any(|(k, v)| k == "Access-Control-Allow-Methods" && v == "GET, OPTIONS"));
        assert!(!opts.headers.iter().any(|(k, _)| k == "Access-Control-Allow-Headers"));

        // 405 on tickets includes Allow header
        let del = c.handle_request(&HttpRequest {
            method: "DELETE".to_owned(),
            target: TICKETS_ROUTE_PATH.to_owned(),
            headers: HashMap::new(),
            body: Vec::new(),
            body_too_large: false,
            remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        });
        assert_eq!(del.status, 405);
        assert!(del.headers.iter().any(|(k, v)| k == "Allow" && v == "GET, POST, OPTIONS"));

        // 405 when ticket_write_tokens is empty includes Allow: GET, OPTIONS
        let read_only_collector = Collector::new(dir.clone(), 1, vec!["read-tok".to_owned()]);
        let post_disabled = read_only_collector.handle_request(&HttpRequest {
            method: "POST".to_owned(),
            target: TICKETS_ROUTE_PATH.to_owned(),
            headers: HashMap::from([("content-type".to_owned(), "application/json".to_owned())]),
            body: br#"{"id":1,"summary":"x"}"#.to_vec(),
            body_too_large: false,
            remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        });
        assert_eq!(post_disabled.status, 405);
        assert!(post_disabled.headers.iter().any(|(k, v)| k == "Allow" && v == "GET, OPTIONS"));

        // RFC3339 strict validation + UTC normalization + github_issue_url allowlist
        assert_eq!(
            normalize_rfc3339("2099-99-99T99:99:99Z", "2026-01-01T00:00:00Z"),
            "2026-01-01T00:00:00Z"
        );
        assert_eq!(
            normalize_rfc3339("2026-02-30T10:00:00Z", "2026-01-01T00:00:00Z"),
            "2026-01-01T00:00:00Z"
        );
        assert_eq!(
            normalize_rfc3339("2026-12-28T10:00:00+08:00", "fallback"),
            "2026-12-28T02:00:00Z"
        );
        assert_eq!(
            sanitize_github_issue_url("https://github.com/ATIpiu/PiuLink-Community/issues/123"),
            "https://github.com/ATIpiu/PiuLink-Community/issues/123"
        );
        assert_eq!(
            sanitize_github_issue_url("https://github.com/evil/repo/issues/123"),
            ""
        );
        assert_eq!(
            sanitize_github_issue_url("https://github.com/ATIpiu/PiuLink-Community/issues/0"),
            ""
        );
        assert_eq!(
            sanitize_github_issue_url("https://github.com/ATIpiu/PiuLink-Community/issues/12/evil"),
            ""
        );

        // Push two tickets with different timezone offsets:
        // Ticket 1: 2026-12-28T10:00:00+08:00 == 02:00:00Z
        // Ticket 2: 2026-12-28T03:00:00Z (newer than Ticket 1!)
        for (id, ts, url) in [
            (1u64, "2026-12-28T10:00:00+08:00", "https://github.com/ATIpiu/PiuLink-Community/issues/42"),
            (2u64, "2026-12-28T03:00:00Z", "https://github.com/other/repo/issues/99"),
        ] {
            let body = format!(
                r#"{{"id":{id},"title":"T{id}","summary":"S{id}","created_at":"{ts}","updated_at":"{ts}","github_issue_url":"{url}"}}"#
            );
            let resp = c.handle_request(&HttpRequest {
                method: "POST".to_owned(),
                target: TICKETS_ROUTE_PATH.to_owned(),
                headers: HashMap::from([
                    ("content-type".to_owned(), "application/json".to_owned()),
                    ("authorization".to_owned(), "Bearer write-tok".to_owned()),
                ]),
                body: body.into_bytes(),
                body_too_large: false,
                remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            });
            assert_eq!(resp.status, 200);
        }

        // Exhaust diagnostics slots completely; GET /piulink/v1/tickets must still succeed
        let _diag_slot = c.slots.try_acquire().expect("acquire sole diagnostic slot");
        assert!(c.slots.try_acquire().is_none());

        // Delete on-disk file to prove GET serves from in-memory cache
        let _ = fs::remove_file(dir.join(PUBLIC_TICKETS_FILE));
        let got = c.handle_request(&HttpRequest {
            method: "GET".to_owned(),
            target: TICKETS_ROUTE_PATH.to_owned(),
            headers: HashMap::new(),
            body: Vec::new(),
            body_too_large: false,
            remote_ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        });
        assert_eq!(got.status, 200);
        let feed: PublicTicketFeed = serde_json::from_slice(&got.body).unwrap();
        assert_eq!(feed.items.len(), 2);
        assert_eq!(feed.items[0].id, 2);
        assert_eq!(feed.items[0].github_issue_url, "");
        assert_eq!(feed.items[1].id, 1);
        assert_eq!(feed.items[1].updated_at, "2026-12-28T02:00:00Z");
        assert_eq!(
            feed.items[1].github_issue_url,
            "https://github.com/ATIpiu/PiuLink-Community/issues/42"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
