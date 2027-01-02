use crate::state::AppleAppState;
use serde::Serialize;
use serde_json::json;
use std::collections::VecDeque;
use std::fs;
use std::io::{self, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const HELP: &str = "\
PiuLink macOS Stateless CLI (Pure Rust)

  piulink-mac --cli doctor [--strict-exit] [--json]
  piulink-mac --cli check [--strict-exit] [--json]
  piulink-mac --cli summary [--strict-exit] [--json]
  piulink-mac --cli status [--json]
  piulink-mac --cli port [--json]
  piulink-mac --cli set-port <1029-65514|default> [--json]
  piulink-mac --cli probe <host[:port]> [--json]
  piulink-mac --cli logs [--lines <n>] [--level <all|warn|error>] [--json]  (max <n> entries per log file)
  piulink-mac --cli skill <show|status|install> [--agent claude|codex|cursor|gemini|agents|all] [--path <dir>] [--json]
  piulink-mac --cli mcp
  piulink-mac --cli version [--json]
";

pub const EMBEDDED_SKILL_MD: &str =
    include_str!("../../../../skills/piulink-diagnose/SKILL.md");
pub const EMBEDDED_REF_WINDOWS: &str =
    include_str!("../../../../skills/piulink-diagnose/references/windows-playbook.md");
pub const EMBEDDED_REF_LINUX_MAC_MOBILE: &str =
    include_str!("../../../../skills/piulink-diagnose/references/linux-macos-mobile.md");
pub const EMBEDDED_REF_METRICS: &str =
    include_str!("../../../../skills/piulink-diagnose/references/metrics-and-thresholds.md");

pub const EMBEDDED_SKILL_FILES: &[(&str, &str)] = &[
    ("SKILL.md", EMBEDDED_SKILL_MD),
    ("references/windows-playbook.md", EMBEDDED_REF_WINDOWS),
    (
        "references/linux-macos-mobile.md",
        EMBEDDED_REF_LINUX_MAC_MOBILE,
    ),
    (
        "references/metrics-and-thresholds.md",
        EMBEDDED_REF_METRICS,
    ),
];

pub const EMBEDDED_SKILL_README: &str = "\
PiuLink AI Diagnostic Skill Package (piulink-diagnose)
======================================================

Extract `piulink-diagnose/` into your AI agent's skills folder:
- Claude Code / Codex / Antigravity: `~/.agents/skills/piulink-diagnose/` or `~/.claude/skills/piulink-diagnose/`
- Cursor: `.cursor/skills/piulink-diagnose/`
- Gemini CLI: `~/.gemini/skills/piulink-diagnose/`
";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MacDiagFinding {
    pub code: &'static str,
    pub severity: &'static str,
    pub summary: String,
    pub suggested_command: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DerivedPorts {
    pub https: u16,
    pub http: u16,
    pub admin: u16,
    pub video: u16,
    pub control: u16,
    pub audio: u16,
    pub rtsp: u16,
    pub companion: u16,
    pub file_transfer: u16,
}

pub fn derived_ports_for(base_http: u16) -> DerivedPorts {
    DerivedPorts {
        https: base_http.saturating_sub(5),
        http: base_http,
        admin: base_http.saturating_add(1),
        video: base_http.saturating_add(9),
        control: base_http.saturating_add(10),
        audio: base_http.saturating_add(11),
        rtsp: base_http.saturating_add(21),
        companion: 48011,
        file_transfer: 48012,
    }
}

pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if (crc & 1) != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

pub fn build_portable_skill_zip() -> Vec<u8> {
    let files = [
        ("piulink-diagnose/SKILL.md", EMBEDDED_SKILL_MD.as_bytes()),
        (
            "piulink-diagnose/README.txt",
            EMBEDDED_SKILL_README.as_bytes(),
        ),
        (
            "piulink-diagnose/references/windows-playbook.md",
            EMBEDDED_REF_WINDOWS.as_bytes(),
        ),
        (
            "piulink-diagnose/references/linux-macos-mobile.md",
            EMBEDDED_REF_LINUX_MAC_MOBILE.as_bytes(),
        ),
        (
            "piulink-diagnose/references/metrics-and-thresholds.md",
            EMBEDDED_REF_METRICS.as_bytes(),
        ),
    ];
    const DOS_TIME: u16 = 0;
    const DOS_DATE: u16 = ((2026 - 1980) << 9) | (1 << 5) | 1;
    const UTF8_FLAG: u16 = 0x0800;

    let total_payload: usize = files.iter().map(|(_, d)| d.len()).sum();
    let mut out = Vec::with_capacity(total_payload + 1024);
    let mut meta = Vec::with_capacity(files.len());
    for (name, data) in files {
        let offset = out.len() as u32;
        let crc = crc32_ieee(data);
        let len = data.len() as u32;
        let nb = name.as_bytes();
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&UTF8_FLAG.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&DOS_TIME.to_le_bytes());
        out.extend_from_slice(&DOS_DATE.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(nb);
        out.extend_from_slice(data);
        meta.push((nb, len, crc, offset));
    }
    let cd_offset = out.len() as u32;
    for &(nb, len, crc, offset) in &meta {
        out.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&UTF8_FLAG.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&DOS_TIME.to_le_bytes());
        out.extend_from_slice(&DOS_DATE.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        out.extend_from_slice(&[0u8; 10]);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(nb);
    }
    let cd_size = out.len() as u32 - cd_offset;
    let count = meta.len() as u16;
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub fn sanitize_cli_log_line(input: &str) -> String {
    let mut s = redact_user_paths(input);
    for key in ["password", "token", "secret", "permit", "authorization"] {
        s = redact_kv_ci(&s, key);
    }
    s
}

fn redact_user_paths(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &input[i..];
        if rest.starts_with("/Users/") {
            out.push_str("/Users/");
            i += "/Users/".len();
            let start = i;
            while i < bytes.len()
                && !matches!(bytes[i], b'/' | b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'')
            {
                i += 1;
            }
            if i > start {
                out.push_str("<USER>");
            }
            continue;
        }
        if i >= 1
            && rest.as_bytes().get(..8).is_some_and(|prefix| {
                prefix.eq_ignore_ascii_case(b":\\users\\")
                    || prefix.eq_ignore_ascii_case(b":/users/")
            })
        {
            out.push_str(&rest[..8]);
            i += 8;
            let start = i;
            while i < bytes.len()
                && !matches!(
                    bytes[i],
                    b'\\' | b'/' | b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\''
                )
            {
                i += 1;
            }
            if i > start {
                out.push_str("<USER>");
            }
            continue;
        }
        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn redact_kv_ci(input: &str, key: &str) -> String {
    let mut s = input.to_string();
    let mut from = 0usize;
    while from < s.len() {
        if !s.is_char_boundary(from) {
            break;
        }
        let lower = s[from..].to_ascii_lowercase();
        let Some(rel) = lower.find(key) else {
            break;
        };
        let pos = from + rel;
        if pos > 0 {
            let prev = s.as_bytes()[pos - 1];
            if prev.is_ascii_alphanumeric() || prev == b'_' {
                from = pos + key.len();
                continue;
            }
        }
        let mut sep = pos + key.len();
        let bytes = s.as_bytes();
        if sep < bytes.len() && matches!(bytes[sep], b'"' | b'\'') {
            sep += 1;
        }
        while sep < bytes.len() && matches!(bytes[sep], b' ' | b'\t') {
            sep += 1;
        }
        if sep >= bytes.len() || !matches!(bytes[sep], b'=' | b':') {
            from = sep;
            continue;
        }
        sep += 1;
        while sep < bytes.len() && matches!(bytes[sep], b' ' | b'\t') {
            sep += 1;
        }
        if sep >= bytes.len() {
            break;
        }
        let start = sep;
        let mut end = start;
        if matches!(bytes[start], b'"' | b'\'') {
            let q = bytes[start];
            end += 1;
            while end < bytes.len() && bytes[end] != q {
                end += 1;
            }
            if end > start + 1 && s.is_char_boundary(start + 1) && s.is_char_boundary(end) {
                s.replace_range((start + 1)..end, "<REDACTED>");
                from = start + 1 + "<REDACTED>".len();
                continue;
            }
        } else {
            while end < bytes.len()
                && !bytes[end].is_ascii_whitespace()
                && !matches!(bytes[end], b',' | b';' | b'}' | b']')
            {
                end += 1;
            }
            if end > start && s.is_char_boundary(start) && s.is_char_boundary(end) {
                s.replace_range(start..end, "<REDACTED>");
                from = start + "<REDACTED>".len();
                continue;
            }
        }
        from = sep;
    }
    s
}

fn classify_log_level(line: &str) -> &'static str {
    let upper = line.to_ascii_uppercase();
    if upper.contains("ERROR")
        || upper.contains("PANIC")
        || upper.contains("CRASH")
        || upper.contains("FATAL")
        || upper.contains("FAILED")
    {
        "error"
    } else if upper.contains("WARN") {
        "warn"
    } else {
        "info"
    }
}

fn probe_local_tcp(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
}

fn parse_probe_host_port(raw: &str) -> Result<(String, u16), String> {
    if raw.is_empty()
        || raw.starts_with('-')
        || raw.len() > 253
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("Invalid probe target. Supply host or host:port.".into());
    }
    if let Some(rest) = raw.strip_prefix('[') {
        let Some((host, tail)) = rest.split_once(']') else {
            return Err("Unclosed '[' in IPv6 probe target.".into());
        };
        if host.is_empty() {
            return Err("Empty IPv6 address in probe target.".into());
        }
        let port = if tail.is_empty() {
            48989
        } else if let Some(p_str) = tail.strip_prefix(':') {
            p_str
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or_else(|| "Invalid port in probe target.".to_string())?
        } else {
            return Err("Invalid IPv6 probe target.".into());
        };
        return Ok((host.to_string(), port));
    }
    if let Some((host, p_str)) = raw.rsplit_once(':') {
        if !host.contains(':') {
            if host.is_empty() {
                return Err("Empty host in probe target.".into());
            }
            let port = p_str
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or_else(|| "Invalid port in probe target.".to_string())?;
            return Ok((host.to_string(), port));
        }
    }
    Ok((raw.to_string(), 48989))
}

fn collect_stateless_state() -> (AppleAppState, bool, bool) {
    #[allow(unused_mut)]
    let mut state = AppleAppState::new(false);
    #[cfg(target_os = "macos")]
    {
        let mut rt = crate::mac_runtime::MacRuntime::new();
        rt.probe_readonly_snapshot(&mut state);
        state.sync_projections();
        let http_listening = probe_local_tcp(state.host_settings.port);
        let companion_listening = probe_local_tcp(48011);
        state.host_settings.running = http_listening;
        return (state, http_listening, companion_listening);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let port = state.host_settings.port;
        let http_listening = probe_local_tcp(port);
        let companion_listening = probe_local_tcp(48011);
        (state, http_listening, companion_listening)
    }
}

pub fn evaluate_mac_findings(
    state: &AppleAppState,
    http_listening: bool,
    companion_listening: bool,
) -> (&'static str, Vec<MacDiagFinding>) {
    let hs = &state.host_settings;
    let mut findings = Vec::new();

    if hs.app_translocated {
        findings.push(MacDiagFinding {
            code: "APP_TRANSLOCATED",
            severity: "error",
            summary: hs
                .app_install_warning
                .clone()
                .unwrap_or_else(|| "PiuLink.app is running under macOS App Translocation; move it to /Applications.".into()),
            suggested_command: "mv PiuLink.app /Applications/ && xattr -dr com.apple.quarantine /Applications/PiuLink.app".into(),
        });
    }
    if !hs.installed {
        findings.push(MacDiagFinding {
            code: "HOST_HELPER_MISSING",
            severity: "error",
            summary: "Embedded PiuLinkHost helper binary was not found inside the bundle.".into(),
            suggested_command: "Reinstall PiuLink.app into /Applications".into(),
        });
    } else if !http_listening {
        findings.push(MacDiagFinding {
            code: "HOST_PORT_NOT_LISTENING",
            severity: "warning",
            summary: format!(
                "Host HTTP port {} is not currently listening (launch PiuLink.app and enable Host).",
                hs.port
            ),
            suggested_command: "open -a /Applications/PiuLink.app".into(),
        });
    }
    if http_listening && !companion_listening {
        findings.push(MacDiagFinding {
            code: "COMPANION_48011_OFFLINE",
            severity: "error",
            summary: "Host HTTP port is active, but Companion mTLS port 48011 is not reachable.".into(),
            suggested_command: "piulink-mac --cli logs --level warn --json".into(),
        });
    }
    if !hs.screen_access_allowed {
        findings.push(MacDiagFinding {
            code: "TCC_SCREEN_CAPTURE_DENIED",
            severity: "error",
            summary: "macOS Screen Recording (ScreenCapture) permission is not granted.".into(),
            suggested_command: "tccutil reset ScreenCapture labs.atipiu.piulink.mac".into(),
        });
    }
    if !hs.input_access_allowed {
        findings.push(MacDiagFinding {
            code: "TCC_ACCESSIBILITY_DENIED",
            severity: "warning",
            summary: "macOS Accessibility permission is not granted (remote sessions will be view-only).".into(),
            suggested_command: "tccutil reset Accessibility labs.atipiu.piulink.mac".into(),
        });
    }

    let has_error = findings.iter().any(|f| f.severity == "error");
    let has_warn = findings.iter().any(|f| f.severity == "warning");
    let overall = if has_error {
        "unhealthy"
    } else if has_warn {
        "degraded"
    } else {
        "healthy"
    };
    (overall, findings)
}

fn read_mac_log_entries(
    custom_dir: Option<&Path>,
    max_lines: usize,
    level_filter: &str,
) -> (Option<PathBuf>, Vec<serde_json::Value>, Vec<serde_json::Value>) {
    let dir = custom_dir
        .map(Path::to_path_buf)
        .or_else(|| user_home_dir().map(|h| h.join("Library").join("Logs").join("PiuLink")));
    let Some(log_dir) = dir else {
        return (None, Vec::new(), Vec::new());
    };
    let mut entries = Vec::new();
    let mut read_errors = Vec::new();
    for file_name in ["host.log", "player.log", "app.log"] {
        let path = log_dir.join(file_name);
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => {
                read_errors.push(json!({
                    "source": file_name,
                    "error": sanitize_cli_log_line(&err.to_string()),
                }));
                continue;
            }
        };
        let mut tail: VecDeque<serde_json::Value> = VecDeque::with_capacity(max_lines.min(1024));
        for raw_line in bytes.split(|&b| b == b'\n') {
            let decoded = String::from_utf8_lossy(raw_line);
            let trimmed = decoded.trim();
            if trimmed.is_empty() {
                continue;
            }
            let clean = sanitize_cli_log_line(trimmed);
            let lvl = classify_log_level(&clean);
            let keep = match level_filter {
                "error" => lvl == "error",
                "warn" | "warning" => lvl == "error" || lvl == "warn",
                _ => true,
            };
            if keep && max_lines > 0 {
                if tail.len() == max_lines {
                    tail.pop_front();
                }
                tail.push_back(json!({
                    "source": file_name,
                    "level": lvl,
                    "line": clean,
                }));
            }
        }
        entries.extend(tail);
    }
    (Some(log_dir), entries, read_errors)
}

fn strict_exit_code(overall: &str, strict: bool) -> u8 {
    if !strict {
        return 0;
    }
    match overall {
        "healthy" => 0,
        "degraded" => 4,
        _ => 3,
    }
}

fn extract_flag_value(args: &mut Vec<String>, flag: &str) -> Result<Option<String>, String> {
    if let Some(idx) = args.iter().position(|a| a == flag) {
        args.remove(idx);
        if idx >= args.len() {
            return Err(format!("Option {flag} requires a value."));
        }
        return Ok(Some(args.remove(idx)));
    }
    Ok(None)
}

fn take_bool_flag(args: &mut Vec<String>, flag: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != flag);
    args.len() != before
}

pub(crate) fn is_rejected_invite_probe_target(raw_target: &str) -> bool {
    let trimmed = raw_target.trim();
    let lower = trimmed.to_ascii_lowercase();
    lower.contains("://")
        || lower.contains("join#")
        || trimmed.contains('#')
        || trimmed.contains('/')
        || trimmed.contains('?')
}

pub(crate) fn probe_target_json(raw_target: &str) -> Result<(bool, serde_json::Value), String> {
    let trimmed = raw_target.trim();
    if is_rejected_invite_probe_target(trimmed) {
        return Err("Pass host[:port] only (raw invite URLs are not accepted by probe).".into());
    }
    let (host, port) = parse_probe_host_port(trimmed)?;
    let target = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    use std::net::ToSocketAddrs as _;
    let start = std::time::Instant::now();
    let resolved = (host.as_str(), port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut it| it.next());
    let (reachable, rtt_ms, detail) = match resolved {
        Some(addr) => match TcpStream::connect_timeout(&addr, Duration::from_secs(3)) {
            Ok(_) => {
                let ms = start.elapsed().as_millis().max(1) as u64;
                (true, Some(ms), format!("Reached {target} in {ms} ms."))
            }
            Err(err) => (false, None, format!("Could not reach {target}: {err}")),
        },
        None => (
            false,
            None,
            format!("Could not resolve target host '{target}'."),
        ),
    };
    Ok((
        reachable,
        json!({
            "target": target,
            "isReachable": reachable,
            "latencyMs": rtt_ms,
            "detail": detail,
        }),
    ))
}

pub(crate) fn build_port_json() -> serde_json::Value {
    let (state, _, _) = collect_stateless_state();
    let ports = derived_ports_for(state.host_settings.port);
    serde_json::to_value(ports).unwrap_or_else(|_| json!({}))
}

pub(crate) fn build_status_json() -> serde_json::Value {
    let (state, http_listening, companion_listening) = collect_stateless_state();
    let hs = &state.host_settings;
    json!({
        "version": VERSION,
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "savedHostCount": state.devices.len(),
        "hostInstalled": hs.installed,
        "hostPort": hs.port,
        "httpListening": http_listening,
        "companionListening": companion_listening,
        "screenAccessAllowed": hs.screen_access_allowed,
        "inputAccessAllowed": hs.input_access_allowed,
        "appTranslocated": hs.app_translocated,
    })
}

pub(crate) fn build_doctor_json() -> (&'static str, serde_json::Value) {
    let (state, http_listening, companion_listening) = collect_stateless_state();
    let hs = &state.host_settings;
    let ports = derived_ports_for(hs.port);
    let (overall, findings) = evaluate_mac_findings(&state, http_listening, companion_listening);
    let (_, warn_logs, _) = read_mac_log_entries(None, 25, "warn");
    let payload = json!({
        "name": "piulink-mac",
        "version": VERSION,
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "overallStatus": overall,
        "findings": findings,
        "savedHostCount": state.devices.len(),
        "customPort": state.custom_port,
        "ports": ports,
        "host": {
            "installed": hs.installed,
            "httpListening": http_listening,
            "companionListening": companion_listening,
            "screenAccessAllowed": hs.screen_access_allowed,
            "screenAccessStatus": hs.screen_access_status,
            "inputAccessAllowed": hs.input_access_allowed,
            "inputAccessStatus": hs.input_access_status,
            "virtualDisplayStatus": hs.virtual_display_status,
            "canCreateVirtualDisplay": hs.can_create_virtual_display,
            "microphoneStatus": hs.microphone_status,
            "virtualMicInstalled": hs.virtual_mic_installed,
            "virtualSpeakerInstalled": hs.virtual_speaker_installed,
            "virtualSpeakerStatus": hs.virtual_speaker_status,
            "audioSink": hs.audio_sink,
            "awdlSuppressEnabled": hs.awdl_suppress_enabled,
            "appTranslocated": hs.app_translocated,
            "appInstallWarning": hs.app_install_warning,
        },
        "recentWarnErrorLogs": warn_logs,
    });
    (overall, payload)
}

pub(crate) fn build_logs_json(
    log_dir_override: Option<&Path>,
    lines: usize,
    level: &str,
) -> serde_json::Value {
    let (dir, entries, read_errors) = read_mac_log_entries(log_dir_override, lines, level);
    json!({
        "logDir": dir.as_ref().map(|d| sanitize_cli_log_line(&d.display().to_string())),
        "linesPerSource": lines,
        "linesScope": "per-source",
        "count": entries.len(),
        "entries": entries,
        "readErrors": read_errors,
    })
}

const SKILL_TARGETS: &[(&str, [&str; 2])] = &[
    ("agents", [".agents", "skills"]),
    ("claude", [".claude", "skills"]),
    ("codex", [".codex", "skills"]),
    ("cursor", [".cursor", "skills"]),
    ("gemini", [".gemini", "skills"]),
];

pub(crate) fn build_skill_status_json(redact_home: bool) -> Result<serde_json::Value, String> {
    let home = user_home_dir().ok_or_else(|| "Unable to resolve user HOME directory.".to_string())?;
    let items: Vec<_> = SKILL_TARGETS
        .iter()
        .map(|(name, rel)| {
            let base = home.join(rel[0]).join(rel[1]).join("piulink-diagnose");
            let skill_path = base.join("SKILL.md");
            let installed = skill_path.exists();
            let up_to_date = installed
                && EMBEDDED_SKILL_FILES.iter().all(|(rel_file, expected)| {
                    fs::read_to_string(base.join(rel_file)).is_ok_and(|c| c == *expected)
                });
            json!({
                "agent": name,
                "path": if redact_home {
                    format!("~/{}/{}/piulink-diagnose/SKILL.md", rel[0], rel[1])
                } else {
                    skill_path.display().to_string()
                },
                "installed": installed,
                "upToDate": up_to_date,
            })
        })
        .collect();
    Ok(json!({
        "skill": "piulink-diagnose",
        "targets": items,
    }))
}

fn skill_cmd(mut args: Vec<String>, as_json: bool) -> Result<u8, String> {
    let agent_filter = extract_flag_value(&mut args, "--agent")?.map(|s| s.to_ascii_lowercase());
    let custom_path = extract_flag_value(&mut args, "--path")?.map(PathBuf::from);
    let action = args.first().map(String::as_str).unwrap_or("show");
    if args.len() > 1 {
        return Err(
            "Usage: piulink-mac --cli skill <show|status|install> [--agent claude|codex|cursor|gemini|agents|all] [--path <dir>] [--json]"
                .into(),
        );
    }

    match action {
        "show" => {
            io::stdout()
                .write_all(EMBEDDED_SKILL_MD.as_bytes())
                .map_err(|e| e.to_string())?;
            Ok(0)
        }
        "status" => {
            let payload = build_skill_status_json(false)?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?
                );
            } else if let Some(items) = payload["targets"].as_array() {
                for item in items {
                    let st = if !item["installed"].as_bool().unwrap_or(false) {
                        "not-installed"
                    } else if item["upToDate"].as_bool().unwrap_or(false) {
                        "up-to-date"
                    } else {
                        "outdated"
                    };
                    println!(
                        "{}\t{}\t{}",
                        item["agent"].as_str().unwrap_or(""),
                        st,
                        item["path"].as_str().unwrap_or("")
                    );
                }
            }
            Ok(0)
        }
        "install" => {
            let mut dest_roots: Vec<(String, PathBuf)> = Vec::new();
            if let Some(dir) = custom_path {
                dest_roots.push(("custom".into(), dir.join("piulink-diagnose")));
            } else {
                let home = user_home_dir()
                    .ok_or_else(|| "Unable to resolve user HOME directory.".to_string())?;
                let filter = agent_filter.as_deref().unwrap_or("all");
                for (name, rel) in SKILL_TARGETS {
                    if filter == "all" || filter == *name {
                        dest_roots.push((
                            (*name).to_string(),
                            home.join(rel[0]).join(rel[1]).join("piulink-diagnose"),
                        ));
                    }
                }
                if dest_roots.is_empty() {
                    return Err(
                        "Invalid --agent. Use claude, codex, cursor, gemini, agents, or all."
                            .into(),
                    );
                }
            }

            let mut installed = Vec::with_capacity(dest_roots.len());
            for (agent, root) in &dest_roots {
                for (rel_file, content) in EMBEDDED_SKILL_FILES {
                    let target_file = root.join(rel_file);
                    if let Some(parent) = target_file.parent() {
                        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    fs::write(&target_file, content.as_bytes()).map_err(|e| e.to_string())?;
                }
                installed.push(json!({
                    "agent": agent,
                    "path": root.join("SKILL.md").display().to_string(),
                    "fileCount": EMBEDDED_SKILL_FILES.len(),
                }));
            }
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "skill": "piulink-diagnose",
                        "installed": installed,
                    }))
                    .map_err(|e| e.to_string())?
                );
            } else {
                for (agent, root) in &dest_roots {
                    println!(
                        "Installed piulink-diagnose ({agent}) -> {}",
                        root.join("SKILL.md").display()
                    );
                }
            }
            Ok(0)
        }
        _ => Err(
            "Usage: piulink-mac --cli skill <show|status|install> [--agent claude|codex|cursor|gemini|agents|all] [--path <dir>] [--json]"
                .into(),
        ),
    }
}

fn run_inner(raw_args: &[String]) -> Result<u8, (u8, String)> {
    let mut args = raw_args.to_vec();
    let as_json = take_bool_flag(&mut args, "--json");
    let strict_exit = take_bool_flag(&mut args, "--strict-exit");
    let sub = args.first().map(String::as_str).unwrap_or("doctor");

    match sub {
        "-h" | "--help" | "help" => {
            print!("{HELP}");
            Ok(0)
        }
        "version" | "--version" | "-V" => {
            if args.len() > 1 {
                return Err((64, "Usage: piulink-mac --cli version [--json]".into()));
            }
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "name": "piulink-mac",
                        "version": VERSION,
                        "platform": std::env::consts::OS,
                        "arch": std::env::consts::ARCH,
                    }))
                    .map_err(|e| (1, e.to_string()))?
                );
            } else {
                println!(
                    "piulink-mac {VERSION} ({}/{})",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                );
            }
            Ok(0)
        }
        "port" => {
            if args.len() > 1 {
                return Err((64, "Usage: piulink-mac --cli port [--json]".into()));
            }
            let (state, _, _) = collect_stateless_state();
            let ports = derived_ports_for(state.host_settings.port);
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&ports).map_err(|e| (1, e.to_string()))?
                );
            } else {
                println!("Base HTTP port: {}", ports.http);
                println!("  TCP {:<5}  HTTPS pairing & control", ports.https);
                println!("  TCP {:<5}  HTTP discovery (/serverinfo)", ports.http);
                println!("  UDP {:<5}  Video stream", ports.video);
                println!("  UDP {:<5}  Input / ENet control", ports.control);
                println!("  UDP {:<5}  Audio stream", ports.audio);
                println!("  TCP {:<5}  RTSP handshake", ports.rtsp);
                println!("  TCP {:<5}  Companion mTLS", ports.companion);
                println!("  TCP {:<5}  File transfer", ports.file_transfer);
            }
            Ok(0)
        }
        "set-port" => {
            if args.len() != 2 {
                return Err((
                    64,
                    "Usage: piulink-mac --cli set-port <1029-65514|default> [--json]".into(),
                ));
            }
            let raw = args[1].trim();
            let parsed_port = if raw.eq_ignore_ascii_case("default") {
                None
            } else {
                let p = raw
                    .parse::<u16>()
                    .map_err(|_| (64, "Invalid port: expected 1029..=65514 or 'default'.".into()))?;
                if !crate::actions::AppleAppController::host_port_valid(p) {
                    return Err((
                        64,
                        "Invalid port: must be between 1029 and 65514 without conflicting with reserved ports.".into(),
                    ));
                }
                Some(p)
            };
            #[cfg(target_os = "macos")]
            {
                crate::mac_runtime::write_host_port(
                    &crate::mac_runtime::host_profile_dir(),
                    parsed_port,
                )
                .map_err(|e| (1, e))?;
            }
            let effective = parsed_port.unwrap_or(48989);
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "port": effective,
                        "ports": derived_ports_for(effective),
                    }))
                    .map_err(|e| (1, e.to_string()))?
                );
            } else {
                println!("Saved macOS Host base port {effective} (restart Host in PiuLink.app to apply).");
            }
            Ok(0)
        }
        "probe" => {
            if args.len() != 2 {
                return Err((
                    64,
                    "Usage: piulink-mac --cli probe <host[:port]> [--json]".into(),
                ));
            }
            let (reachable, payload) = probe_target_json(&args[1]).map_err(|e| (64, e))?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).map_err(|e| (1, e.to_string()))?
                );
            } else if let Some(detail) = payload["detail"].as_str() {
                println!("{detail}");
            }
            Ok(if reachable { 0 } else { 2 })
        }
        "discover" => {
            #[cfg(target_os = "macos")]
            let hosts = crate::mac_runtime::discover_lan_hosts_with_port(
                crate::mac_runtime::load_custom_port(),
            );
            #[cfg(not(target_os = "macos"))]
            let hosts: Vec<crate::state::DiscoveredHost> = Vec::new();
            let payload = json!({
                "ok": true,
                "count": hosts.len(),
                "hosts": hosts,
            });
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).map_err(|e| (1, e.to_string()))?
                );
            } else if hosts.is_empty() {
                println!("No LAN hosts discovered.");
            } else {
                for h in &hosts {
                    println!("{}\t{}", h.name, h.address);
                }
            }
            Ok(0)
        }
        "status" => {
            if args.len() > 1 {
                return Err((64, "Usage: piulink-mac --cli status [--json]".into()));
            }
            let payload = build_status_json();
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).map_err(|e| (1, e.to_string()))?
                );
            } else {
                println!(
                    "piulink-mac {VERSION} | savedHosts={} | hostPort={} (listening={}) | companion48011={} | screenTCC={} | inputTCC={}",
                    payload["savedHostCount"],
                    payload["hostPort"],
                    payload["httpListening"],
                    payload["companionListening"],
                    payload["screenAccessAllowed"],
                    payload["inputAccessAllowed"]
                );
            }
            Ok(0)
        }
        "doctor" | "check" | "summary" => {
            if args.len() > 1 {
                return Err((
                    64,
                    format!("Usage: piulink-mac --cli {sub} [--strict-exit] [--json]"),
                ));
            }
            let (overall, payload) = build_doctor_json();
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).map_err(|e| (1, e.to_string()))?
                );
            } else {
                println!("=== PiuLink macOS Doctor ({overall}) ===");
                println!(
                    "Version: {VERSION} ({}/{}) | Saved hosts: {} | Base port: {} (HTTP={}, Companion48011={})",
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    payload["savedHostCount"],
                    payload["ports"]["http"],
                    payload["host"]["httpListening"],
                    payload["host"]["companionListening"]
                );
                println!(
                    "TCC: ScreenCapture={} | Accessibility={} | AppTranslocated={}",
                    payload["host"]["screenAccessAllowed"],
                    payload["host"]["inputAccessAllowed"],
                    payload["host"]["appTranslocated"]
                );
                if let Some(findings) = payload["findings"].as_array() {
                    for f in findings {
                        println!(
                            "  [{}] {}: {} -> `{}`",
                            f["severity"].as_str().unwrap_or("").to_ascii_uppercase(),
                            f["code"].as_str().unwrap_or(""),
                            f["summary"].as_str().unwrap_or(""),
                            f["suggestedCommand"].as_str().unwrap_or("")
                        );
                    }
                }
            }
            Ok(strict_exit_code(overall, strict_exit))
        }
        "logs" => {
            args.remove(0);
            let lines = match extract_flag_value(&mut args, "--lines").map_err(|e| (64, e))? {
                Some(raw) => raw
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n >= 1)
                    .map(|n| n.min(300))
                    .ok_or_else(|| (64, "Option --lines requires a positive integer.".into()))?,
                None => 50,
            };
            let level = extract_flag_value(&mut args, "--level")
                .map_err(|e| (64, e))?
                .unwrap_or_else(|| "all".into())
                .to_ascii_lowercase();
            if !matches!(level.as_str(), "all" | "warn" | "warning" | "error") {
                return Err((64, "Invalid --level: expected all|warn|error.".into()));
            }
            let log_dir_override = extract_flag_value(&mut args, "--log-dir")
                .map_err(|e| (64, e))?
                .map(PathBuf::from);
            if !args.is_empty() {
                return Err((
                    64,
                    "Usage: piulink-mac --cli logs [--lines <n> (per source)] [--level <all|warn|error>] [--json]"
                        .into(),
                ));
            }
            let payload = build_logs_json(log_dir_override.as_deref(), lines, &level);
            let has_read_errors = payload["readErrors"]
                .as_array()
                .is_some_and(|items| !items.is_empty());
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).map_err(|e| (1, e.to_string()))?
                );
            } else {
                if let Some(errs) = payload["readErrors"].as_array() {
                    for err in errs {
                        eprintln!(
                            "[{}][read-error] {}",
                            err["source"].as_str().unwrap_or("log"),
                            err["error"].as_str().unwrap_or("unknown error")
                        );
                    }
                }
                if payload["entries"]
                    .as_array()
                    .is_none_or(|items| items.is_empty())
                {
                    println!("No matching macOS log entries found (level={level}).");
                } else if let Some(entries) = payload["entries"].as_array() {
                    for item in entries {
                        println!(
                            "[{}][{}] {}",
                            item["source"].as_str().unwrap_or("log"),
                            item["level"].as_str().unwrap_or("info"),
                            item["line"].as_str().unwrap_or("")
                        );
                    }
                }
            }
            Ok(if has_read_errors { 1 } else { 0 })
        }
        "skill" => {
            args.remove(0);
            skill_cmd(args, as_json).map_err(|msg| (64, msg))
        }
        "mcp" => {
            if args.len() > 1 {
                return Err((64, "Usage: piulink-mac --cli mcp".into()));
            }
            crate::mcp::run_mcp_stdio().map_err(|e| (1, e))
        }
        other => Err((
            64,
            format!("Invalid command '{other}'. Run `piulink-mac --cli --help`."),
        )),
    }
}

pub fn run_cli(raw_args: &[String]) -> u8 {
    let as_json = raw_args.iter().any(|a| a == "--json");
    match run_inner(raw_args) {
        Ok(code) => code,
        Err((code, msg)) => {
            if as_json {
                if let Ok(s) = serde_json::to_string_pretty(&json!({ "error": msg })) {
                    println!("{s}");
                }
            } else {
                eprintln!("{msg}");
            }
            code
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv6_probe_target_round_trips_with_brackets() {
        let (_, payload) = probe_target_json("[::1]:48989").unwrap();
        let target = payload["target"].as_str().unwrap();
        assert_eq!(target, "[::1]:48989");
        assert_eq!(parse_probe_host_port(target).unwrap(), ("::1".into(), 48989));
        assert!(payload["detail"].as_str().unwrap().contains(target));
    }

    #[test]
    fn mcp_skill_status_uses_only_home_relative_paths() {
        let status = build_skill_status_json(true).unwrap();
        for target in status["targets"].as_array().unwrap() {
            assert!(target["path"].as_str().unwrap().starts_with("~/."));
        }
    }

    fn read_u16(buf: &[u8], off: usize) -> u16 {
        u16::from_le_bytes([buf[off], buf[off + 1]])
    }

    fn read_u32(buf: &[u8], off: usize) -> u32 {
        u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
    }

    #[test]
    fn portable_skill_zip_embeds_skill_and_all_references_with_valid_crcs() {
        let zip = build_portable_skill_zip();
        assert!(zip.starts_with(b"PK\x03\x04"));
        let eocd_pos = zip
            .windows(4)
            .rposition(|w| w == b"PK\x05\x06")
            .expect("eocd");
        assert_eq!(read_u16(&zip, eocd_pos + 8), 5);
        assert_eq!(read_u16(&zip, eocd_pos + 10), 5);
        let cd_size = read_u32(&zip, eocd_pos + 12) as usize;
        let cd_off = read_u32(&zip, eocd_pos + 16) as usize;
        assert_eq!(cd_off + cd_size, eocd_pos);

        let mut cursor = 0usize;
        let mut names = Vec::new();
        for _ in 0..5 {
            assert_eq!(&zip[cursor..cursor + 4], b"PK\x03\x04");
            let crc_expected = read_u32(&zip, cursor + 14);
            let len = read_u32(&zip, cursor + 18) as usize;
            let name_len = read_u16(&zip, cursor + 26) as usize;
            let extra_len = read_u16(&zip, cursor + 28) as usize;
            let name = std::str::from_utf8(&zip[cursor + 30..cursor + 30 + name_len]).unwrap();
            let data_start = cursor + 30 + name_len + extra_len;
            let data = &zip[data_start..data_start + len];
            assert_eq!(crc32_ieee(data), crc_expected);
            names.push(name.to_string());
            cursor = data_start + len;
        }
        assert_eq!(cursor, cd_off);
        assert_eq!(
            names,
            vec![
                "piulink-diagnose/SKILL.md",
                "piulink-diagnose/README.txt",
                "piulink-diagnose/references/windows-playbook.md",
                "piulink-diagnose/references/linux-macos-mobile.md",
                "piulink-diagnose/references/metrics-and-thresholds.md",
            ]
        );
        for (_, content) in EMBEDDED_SKILL_FILES {
            assert!(!content.contains("C:\\Users\\"));
            assert!(!content.contains("192.168."));
        }
    }

    #[test]
    fn cli_subcommands_and_skill_installer_work_statelessly() {
        assert_eq!(run_cli(&["version".into(), "--json".into()]), 0);
        assert_eq!(run_cli(&["port".into(), "--json".into()]), 0);
        assert_eq!(run_cli(&["doctor".into(), "--json".into()]), 0);
        assert_eq!(run_cli(&["unknown-cmd".into(), "--json".into()]), 64);

        let tmp = std::env::temp_dir().join(format!(
            "piulink-mac-cli-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&tmp).unwrap();
        let skill_dir = tmp.join("skills");
        assert_eq!(
            run_cli(&[
                "skill".into(),
                "install".into(),
                "--path".into(),
                skill_dir.display().to_string(),
                "--json".into(),
            ]),
            0
        );
        assert!(skill_dir.join("piulink-diagnose").join("SKILL.md").is_file());
        assert!(skill_dir
            .join("piulink-diagnose")
            .join("references")
            .join("linux-macos-mobile.md")
            .is_file());

        let log_dir = tmp.join("logs");
        fs::create_dir_all(&log_dir).unwrap();
        fs::write(
            log_dir.join("host.log"),
            "INFO started at /Users/alice/Library/Logs\nERROR failed token=secret123\n",
        )
        .unwrap();
        let (_, entries, read_errors) = read_mac_log_entries(Some(&log_dir), 10, "warn");
        assert!(read_errors.is_empty());
        assert_eq!(entries.len(), 1);
        let line = entries[0]["line"].as_str().unwrap();
        assert!(!line.contains("secret123"));
        assert!(line.contains("<REDACTED>"));
        assert_eq!(
            sanitize_cli_log_line("path /Users/alice/Library/Logs"),
            "path /Users/<USER>/Library/Logs"
        );
        // UTF-8 multi-byte text before/inside Windows & macOS paths must redact cleanly without panic.
        assert_eq!(
            sanitize_cli_log_line("中文日志 C:\\Users\\张三\\AppData\\Local"),
            "中文日志 C:\\Users\\<USER>\\AppData\\Local"
        );
        assert_eq!(
            sanitize_cli_log_line("路径 /Users/测试用户/Desktop"),
            "路径 /Users/<USER>/Desktop"
        );

        // Invalid UTF-8 bytes must be decoded lossily instead of dropping the entire file.
        let mut mixed_bytes = b"ERROR invalid \xff\xfe bytes here\nINFO after bad utf8\n".to_vec();
        mixed_bytes.extend_from_slice(b"WARN tail warning\n");
        fs::write(log_dir.join("player.log"), &mixed_bytes).unwrap();
        let (_, player_entries, player_errs) = read_mac_log_entries(Some(&log_dir), 5, "warn");
        assert!(player_errs.is_empty());
        let player_only: Vec<_> = player_entries
            .iter()
            .filter(|e| e["source"].as_str() == Some("player.log"))
            .collect();
        assert_eq!(player_only.len(), 2);
        let _ = fs::remove_file(log_dir.join("player.log"));

        // --level filtering must happen BEFORE --lines tail truncation.
        let mut many_lines = String::from("ERROR early crash before info flood\n");
        for idx in 0..20 {
            many_lines.push_str(&format!("INFO heartbeat {idx}\n"));
        }
        fs::write(log_dir.join("host.log"), &many_lines).unwrap();
        let (_, err_entries, _) = read_mac_log_entries(Some(&log_dir), 5, "error");
        assert_eq!(err_entries.len(), 1);
        assert!(err_entries[0]["line"]
            .as_str()
            .unwrap()
            .contains("early crash"));

        // probe target validation allows valid hostnames containing "invite",
        // while rejecting invite URLs / fragments.
        assert!(!is_rejected_invite_probe_target("invite-box.local"));
        assert!(!is_rejected_invite_probe_target("invite-box.local:48989"));
        assert!(is_rejected_invite_probe_target(
            "https://47.93.41.226:8443/piulink/join#abc.def"
        ));
        assert!(is_rejected_invite_probe_target("piulink://invite/abc"));
        assert!(is_rejected_invite_probe_target("join#abc.def"));
        assert!(probe_target_json("https://example.com/join#abc").is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn evaluate_mac_findings_reports_tcc_and_translocation_with_strict_codes() {
        let mut state = AppleAppState::new(false);
        state.host_settings.installed = true;
        state.host_settings.screen_access_allowed = true;
        state.host_settings.input_access_allowed = true;
        state.host_settings.app_translocated = false;

        let (overall, findings) = evaluate_mac_findings(&state, true, true);
        assert_eq!(overall, "healthy");
        assert!(findings.is_empty());
        assert_eq!(strict_exit_code(overall, true), 0);

        state.host_settings.input_access_allowed = false;
        let (overall_deg, _) = evaluate_mac_findings(&state, true, true);
        assert_eq!(overall_deg, "degraded");
        assert_eq!(strict_exit_code(overall_deg, true), 4);

        state.host_settings.screen_access_allowed = false;
        let (overall_unhealthy, findings_err) = evaluate_mac_findings(&state, true, true);
        assert_eq!(overall_unhealthy, "unhealthy");
        assert!(findings_err.iter().any(|f| f.code == "TCC_SCREEN_CAPTURE_DENIED"));
        assert_eq!(strict_exit_code(overall_unhealthy, true), 3);
    }
}
