use super::{exe_path, outln, output_error, print_json, Error, USAGE};
use crate::{devices::cli as profiles, settings};
use serde_json::json;
use std::{
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::atomic::AtomicBool,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    System::Console::{GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE},
};

pub(super) struct DiagFlags<'a> {
    json: bool,
    upload: bool,
    dry_run: bool,
    yes: bool,
    description: &'a str,
}

pub(super) fn parse_diag_flags<'a>(
    options: &[&'a str],
    trailing_json: bool,
    allow_upload_flag: bool,
) -> Result<DiagFlags<'a>, Error> {
    let mut flags = DiagFlags {
        json: trailing_json,
        upload: !allow_upload_flag,
        dry_run: false,
        yes: false,
        description: "",
    };
    let mut i = 0;
    while i < options.len() {
        match options[i] {
            "--json" => flags.json = true,
            "--upload" if allow_upload_flag => flags.upload = true,
            "--dry-run" => flags.dry_run = true,
            "--yes" | "-y" => flags.yes = true,
            "--description" | "-d" => {
                i += 1;
                let Some(val) = options.get(i) else {
                    return Err(Error::Usage(
                        "Option --description requires a value.".into(),
                    ));
                };
                flags.description = val;
            }
            other => {
                return Err(Error::Usage(format!(
                    "Invalid option {other}. Run piulink --help."
                )));
            }
        }
        i += 1;
    }
    Ok(flags)
}

pub(super) fn is_stdin_tty() -> bool {
    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if handle.is_null() {
        return false;
    }
    let mut mode = 0u32;
    unsafe { GetConsoleMode(handle, &mut mode) != 0 }
}

pub(super) fn confirm_log_upload(preview_json: &str, assume_yes: bool) -> Result<bool, Error> {
    let mut err = io::stderr().lock();
    writeln!(
        err,
        "The upload includes app metadata, allowlisted events and your description. Review your description for private information."
    )
    .map_err(output_error)?;
    writeln!(err, "--- Sanitized Diagnostic Payload Preview ---").map_err(output_error)?;
    writeln!(err, "{preview_json}").map_err(output_error)?;
    writeln!(err, "--------------------------------------------").map_err(output_error)?;
    if assume_yes {
        return Ok(true);
    }
    if !is_stdin_tty() {
        return Err(Error::Operation(
            "User confirmation required before uploading diagnostic logs. Show the sanitized preview above to the user first, then confirm interactively or pass --yes after explicit user approval.".into(),
        ));
    }
    write!(
        err,
        "Allow uploading this app-only anonymized diagnostic log (no personal privacy data)? [y/N]: "
    )
    .map_err(output_error)?;
    err.flush().map_err(output_error)?;
    drop(err);
    let mut reply = String::new();
    io::stdin()
        .read_line(&mut reply)
        .map_err(|_| Error::Operation("Could not read confirmation input.".into()))?;
    Ok(matches!(
        reply.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

pub(super) fn diagnose(options: &[&str], trailing_json: bool, cancel: &AtomicBool) -> Result<u8, Error> {
    let flags = parse_diag_flags(options, trailing_json, true)?;
    let exe = exe_path();
    let version = settings::installed_version_label(&exe);
    let env = settings::diagnostic_env_summary();
    let saved_count = profiles::hosts().map(|list| list.len()).unwrap_or(0);
    let custom_port = crate::devices::custom_port();
    let events = settings::diagnostic_events_json();
    let local_host = match settings::query_local_access_summary(&exe, cancel) {
        settings::LocalHostPoll::Ready(summary) => json!({
            "installed": summary.installed,
            "ready": summary.ready,
            "enabled": summary.enabled,
            "hasPhysicalDisplay": summary.has_physical_display,
            "displayReady": summary.display_ready,
            "vddInstalled": summary.vdd_installed,
        }),
        settings::LocalHostPoll::Offline(summary) => json!({
            "installed": summary.installed,
            "ready": false,
            "enabled": false,
            "hasPhysicalDisplay": false,
            "displayReady": false,
            "vddInstalled": false,
        }),
        settings::LocalHostPoll::TransientBusy => json!({
            "installed": settings::local_host_installed(&exe),
            "ready": false,
            "enabled": false,
            "hasPhysicalDisplay": false,
            "displayReady": false,
            "vddInstalled": false,
        }),
    };
    let report = json!({
        "schema": 1,
        "scope": "app-only",
        "version": version,
        "env": env,
        "savedHostCount": saved_count,
        "customPort": custom_port,
        "localHost": local_host,
        "recentEvents": events,
    });
    if flags.json {
        if !flags.upload && !flags.dry_run { print_json(&report)?; }
    } else {
        outln(format_args!("=== PiuLink Client App-Only Diagnostics ==="))?;
        outln(format_args!("Version: {} | {}", report["version"].as_str().unwrap_or(""), env))?;
        outln(format_args!(
            "Saved hosts: {saved_count} | Custom port: {}",
            custom_port.map_or_else(|| "default (48989)".to_string(), |p| p.to_string())
        ))?;
        outln(format_args!(
            "Local Host: installed={} ready={} inviteEnabled={}",
            report["localHost"]["installed"],
            report["localHost"]["ready"],
            report["localHost"]["enabled"]
        ))?;
        outln(format_args!("Recent sanitized events: {}", events.len()))?;
    }
    if flags.upload || flags.dry_run {
        return execute_consent_upload(&exe, flags.description, flags.yes, flags.dry_run, flags.json, Some(&report));
    }
    Ok(0)
}

pub(super) fn upload_logs(options: &[&str], trailing_json: bool) -> Result<u8, Error> {
    let flags = parse_diag_flags(options, trailing_json, false)?;
    execute_consent_upload(&exe_path(), flags.description, flags.yes, flags.dry_run, flags.json, None)
}

pub(super) fn execute_consent_upload(
    exe: &PathBuf,
    description: &str,
    assume_yes: bool,
    dry_run: bool,
    json_output: bool,
    report: Option<&serde_json::Value>,
) -> Result<u8, Error> {
    let write_result = |mut result: serde_json::Value| {
        if let Some(report) = report { result["report"] = report.clone(); }
        print_json(&result)
    };
    let preview = settings::preview_diagnostics_json(exe, description)?;
    if dry_run {
        if json_output {
            let payload: serde_json::Value = serde_json::from_str(&preview)
                .map_err(|e| Error::Operation(format!("Could not parse diagnostic preview ({e}).")))?;
            write_result(json!({
                "dryRun": true,
                "scope": "app-only",
                "privacyGuarantee": "Includes app metadata, allowlisted events and the description you provided. Review the description for private information before uploading.",
                "payload": payload,
            }))?;
        } else {
            outln(format_args!("Local preview. Review the description before uploading."))?;
            outln(format_args!("{preview}"))?;
        }
        return Ok(0);
    }
    let confirmed = match confirm_log_upload(&preview, assume_yes) {
        Ok(value) => value,
        Err(Error::Operation(msg)) if !assume_yes && !is_stdin_tty() => {
            eprintln!("{msg}");
            return Ok(2);
        }
        Err(err) => return Err(err),
    };
    if !confirmed {
        eprintln!("Diagnostic upload cancelled by user.");
        if json_output {
            write_result(json!({ "uploaded": false, "cancelled": true }))?;
        }
        return Ok(0);
    }
    let receipt = settings::upload_diagnostics_cli(&preview)?;
    if json_output {
        write_result(json!({ "uploaded": true, "receipt": receipt }))?;
    } else {
        outln(format_args!("Uploaded app-only diagnostic report. Receipt ID: {receipt}"))?;
    }
    Ok(0)
}

const EMBEDDED_DIAGNOSE_SKILL: &str = include_str!("../../../../../skills/piulink-diagnose/SKILL.md");
const EMBEDDED_DIAGNOSE_SKILL_FILES: &[(&str, &str)] = &[
    (
        "SKILL.md",
        include_str!("../../../../../skills/piulink-diagnose/SKILL.md"),
    ),
    (
        "references/windows-playbook.md",
        include_str!("../../../../../skills/piulink-diagnose/references/windows-playbook.md"),
    ),
    (
        "references/linux-macos-mobile.md",
        include_str!("../../../../../skills/piulink-diagnose/references/linux-macos-mobile.md"),
    ),
    (
        "references/metrics-and-thresholds.md",
        include_str!("../../../../../skills/piulink-diagnose/references/metrics-and-thresholds.md"),
    ),
];

pub(super) fn version_cmd(json_output: bool) -> Result<(), Error> {
    let exe = exe_path();
    let version = settings::installed_version_label(&exe);
    if json_output {
        print_json(&json!({
            "name": "piulink",
            "version": version,
            "platform": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
        }))
    } else {
        outln(format_args!(
            "piulink {} ({}/{})",
            version,
            std::env::consts::OS,
            std::env::consts::ARCH
        ))
    }
}

pub(super) fn status_cmd(json_output: bool) -> Result<(), Error> {
    let exe = exe_path();
    let version = settings::installed_version_label(&exe);
    let env = settings::diagnostic_env_summary();
    let saved_count = profiles::hosts().map(|list| list.len()).unwrap_or(0);
    let custom_port = crate::devices::custom_port();
    if json_output {
        print_json(&json!({
            "version": version,
            "env": env,
            "savedHostCount": saved_count,
            "customPort": custom_port,
        }))
    } else {
        outln(format_args!(
            "Version: {} | Saved hosts: {} | Custom port: {}",
            version,
            saved_count,
            custom_port.map_or_else(|| "default (48989)".to_string(), |p| p.to_string())
        ))
    }
}

pub(super) fn tunnel_cmd(json_output: bool) -> Result<u8, Error> {
    let udp_port = std::net::UdpSocket::bind("0.0.0.0:0")
        .ok()
        .and_then(|s| s.local_addr().ok())
        .map(|a| a.port());
    let udp_ok = udp_port.is_some();

    let start = std::time::Instant::now();
    let stun_ok = std::net::ToSocketAddrs::to_socket_addrs(&("stun.l.google.com", 19302))
        .ok()
        .and_then(|mut addrs| addrs.next())
        .is_some_and(|addr| {
            std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(3)).is_ok()
        });
    let rtt_ms = if stun_ok {
        Some(start.elapsed().as_millis() as u64)
    } else {
        None
    };
    let stun_udp = if udp_ok {
        settings::quick_stun_udp_ping()
    } else {
        None
    };
    let stun_udp_ok = stun_udp.is_some();
    let stun_udp_target = stun_udp.as_ref().map(|(t, _)| t.as_str());
    let stun_udp_rtt_ms = stun_udp.as_ref().map(|(_, ms)| *ms);

    if json_output {
        print_json(&json!({
            "udpSocketBindOk": udp_ok,
            "ephemeralUdpPort": udp_port,
            "stunUdpProbeOk": stun_udp_ok,
            "stunUdpTarget": stun_udp_target,
            "stunUdpRttMs": stun_udp_rtt_ms,
            "stunTcpProbeOk": stun_ok,
            "stunRttMs": rtt_ms,
        }))?;
    } else {
        outln(format_args!(
            "UDP bind: {}",
            udp_port.map_or_else(|| "FAILED".to_string(), |p| format!("OK (port {p})"))
        ))?;
        outln(format_args!(
            "STUN UDP Binding probe: {}",
            stun_udp.as_ref().map_or_else(
                || "UNREACHABLE (run `piulink qos-probe` for loss/jitter detail)".to_string(),
                |(t, ms)| format!("OK ({t} in {ms} ms)"),
            )
        ))?;
        outln(format_args!(
            "STUN TCP fallback probe: {}",
            rtt_ms.map_or_else(|| "UNREACHABLE".to_string(), |ms| format!("OK ({ms} ms)"))
        ))?;
    }
    Ok(if udp_ok { 0 } else { 2 })
}

pub(super) fn qos_probe_cmd(options: &[&str], json_output: bool) -> Result<u8, Error> {
    if options.len() > 1 {
        return Err(Error::Usage(
            "Usage: piulink qos-probe [host[:port]] [--json]".into(),
        ));
    }
    let custom_target = options.first().copied();
    let report = settings::run_udp_qos_probe_report(custom_target).map_err(Error::Usage)?;
    let ok = report.udp_socket_bind_ok && report.reachable;
    if json_output {
        print_json(&report)?;
    } else {
        let target_label = report.target.as_deref().unwrap_or("default STUN pool");
        outln(format_args!("UDP QoS ({target_label}): {}", report.verdict))?;
        if let (Some(base), Some(burst)) = (&report.baseline, &report.burst) {
            outln(format_args!(
                "  Baseline: {}/{} recv (loss {}%, avg {}ms, jitter {}ms) | Burst: {}/{} recv (loss {}%, avg {}ms, jitter {}ms)",
                base.received,
                base.sent,
                base.loss_pct,
                base.avg_rtt_ms,
                base.jitter_ms,
                burst.received,
                burst.sent,
                burst.loss_pct,
                burst.avg_rtt_ms,
                burst.jitter_ms,
            ))?;
        }
    }
    Ok(if ok { 0 } else { 2 })
}

pub(super) fn stream_stats_cmd(json_output: bool) -> Result<(), Error> {
    let stream_events = filter_stream_events(&settings::diagnostic_events_json(), 20);
    if json_output {
        print_json(&json!({
            "count": stream_events.len(),
            "streamEvents": stream_events,
        }))
    } else if stream_events.is_empty() {
        outln(format_args!("No recent stream quality events recorded."))
    } else {
        for ev in stream_events {
            outln(format_args!("{ev}"))?;
        }
        Ok(())
    }
}

pub(super) fn filter_stream_events(all: &[serde_json::Value], max_count: usize) -> Vec<serde_json::Value> {
    all.iter()
        .filter(|ev| {
            let s = ev.to_string().to_ascii_lowercase();
            s.contains("stream") || s.contains("decode") || s.contains("fps") || s.contains("bitrate")
        })
        .rev()
        .take(max_count)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

pub(super) fn filter_error_warn_events(all: &[serde_json::Value], max_count: usize) -> Vec<serde_json::Value> {
    all.iter()
        .filter(|ev| {
            ev.get("level")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|level| {
                    matches!(
                        level.to_ascii_lowercase().as_str(),
                        "error" | "err" | "warn" | "warning"
                    )
                })
        })
        .rev()
        .take(max_count)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

pub(super) fn logs_cmd(options: &[&str], json_output: bool) -> Result<(), Error> {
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
        } else if options[i] == "--json" {
            i += 1;
        } else {
            return Err(Error::Usage(USAGE.into()));
        }
    }
    let all = settings::diagnostic_events_json();
    let start = all.len().saturating_sub(lines);
    let recent = &all[start..];
    if json_output {
        print_json(&json!({
            "platform": "windows-client",
            "count": recent.len(),
            "events": recent,
        }))
    } else if recent.is_empty() {
        outln(format_args!("No recent anonymized client diagnostic events."))
    } else {
        for ev in recent {
            outln(format_args!("{ev}"))?;
        }
        Ok(())
    }
}

pub(super) fn skill_cmd(options: &[&str], json_output: bool) -> Result<u8, Error> {
    let sub = options.iter().copied().find(|a| !a.starts_with('-')).unwrap_or("show");
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    let targets = [
        ("agents", [".agents", "skills"]),
        ("claude", [".claude", "skills"]),
        ("codex", [".codex", "skills"]),
        ("cursor", [".cursor", "skills"]),
        ("gemini", [".gemini", "skills"]),
    ];

    match sub {
        "show" => {
            io::stdout()
                .write_all(EMBEDDED_DIAGNOSE_SKILL.as_bytes())
                .map_err(|e| Error::Operation(e.to_string()))?;
            Ok(0)
        }
        "status" => {
            let Some(home) = home else {
                return Err(Error::Operation("Unable to determine user home directory.".into()));
            };
            let items: Vec<_> = targets
                .iter()
                .map(|(name, rel)| {
                    let root = home.join(rel[0]).join(rel[1]).join("piulink-diagnose");
                    let path = root.join("SKILL.md");
                    let installed = path.exists();
                    let up_to_date = installed
                        && EMBEDDED_DIAGNOSE_SKILL_FILES.iter().all(|(rel_file, expected)| {
                            std::fs::read_to_string(root.join(rel_file))
                                .is_ok_and(|c| c == *expected)
                        });
                    json!({
                        "agent": name,
                        "path": path.display().to_string(),
                        "installed": installed,
                        "upToDate": up_to_date,
                    })
                })
                .collect();
            if json_output {
                print_json(&json!({ "skill": "piulink-diagnose", "targets": items }))?;
            } else {
                for item in &items {
                    let state = if !item["installed"].as_bool().unwrap_or(false) {
                        "not-installed"
                    } else if item["upToDate"].as_bool().unwrap_or(false) {
                        "up-to-date"
                    } else {
                        "outdated"
                    };
                    outln(format_args!(
                        "{}\t{}\t{}",
                        item["agent"].as_str().unwrap_or(""),
                        state,
                        item["path"].as_str().unwrap_or("")
                    ))?;
                }
            }
            Ok(0)
        }
        "install" => {
            let mut agent_filter: Option<String> = None;
            let mut custom_path: Option<PathBuf> = None;
            let mut i = 0;
            while i < options.len() {
                match options[i] {
                    "--agent" => {
                        let Some(val) = options.get(i + 1) else {
                            return Err(Error::Usage("Option --agent requires a value.".into()));
                        };
                        agent_filter = Some(val.to_ascii_lowercase());
                        i += 2;
                    }
                    "--path" => {
                        let Some(val) = options.get(i + 1) else {
                            return Err(Error::Usage("Option --path requires a value.".into()));
                        };
                        custom_path = Some(PathBuf::from(val));
                        i += 2;
                    }
                    _ => i += 1,
                }
            }

            let mut dests: Vec<(String, PathBuf)> = Vec::new();
            if let Some(dir) = custom_path {
                dests.push((
                    "custom".to_string(),
                    dir.join("piulink-diagnose").join("SKILL.md"),
                ));
            } else {
                let Some(home) = home else {
                    return Err(Error::Operation("Unable to determine user home directory.".into()));
                };
                let filter = agent_filter.as_deref().unwrap_or("all");
                for (name, rel) in &targets {
                    if filter == "all" || filter == *name {
                        dests.push((
                            (*name).to_string(),
                            home.join(rel[0]).join(rel[1]).join("piulink-diagnose").join("SKILL.md"),
                        ));
                    }
                }
                if dests.is_empty() {
                    return Err(Error::Usage(
                        "Invalid --agent. Use claude, codex, cursor, gemini, agents, or all.".into(),
                    ));
                }
            }

            let mut installed = Vec::with_capacity(dests.len());
            for (agent, path) in &dests {
                let root = path
                    .parent()
                    .ok_or_else(|| Error::Operation("Invalid skill destination path.".into()))?;
                for (rel_file, content) in EMBEDDED_DIAGNOSE_SKILL_FILES {
                    let target_file = root.join(rel_file);
                    if let Some(parent) = target_file.parent() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| Error::Operation(e.to_string()))?;
                    }
                    std::fs::write(&target_file, content.as_bytes())
                        .map_err(|e| Error::Operation(e.to_string()))?;
                }
                installed.push(json!({
                    "agent": agent,
                    "path": path.display().to_string(),
                    "fileCount": EMBEDDED_DIAGNOSE_SKILL_FILES.len(),
                }));
            }
            if json_output {
                print_json(&json!({ "skill": "piulink-diagnose", "installed": installed }))?;
            } else {
                for (agent, path) in &dests {
                    outln(format_args!(
                        "Installed piulink-diagnose ({agent}) -> {}",
                        path.display()
                    ))?;
                }
            }
            Ok(0)
        }
        _ => Err(Error::Usage(
            "Usage: piulink skill <show|status|install> [--agent claude|codex|cursor|gemini|agents|all] [--path DIR] [--json]".into(),
        )),
    }
}
