use super::{
    displays::{collect_displays, load_driver_install_warnings, print_displays, read_recovery_log_tail, DisplaySummary},
    emit_usage_error,
    logs::{locate_stream_log_path, print_stream_log_summary, read_tail_lines, summarize_stream_log_lines, StreamLogSummary},
    take_bool_flag, Result,
};
use anyhow::bail;
use piulink_host_core::access_authority::DeviceAccessAuthority;
use piulink_host_core::companion::collect_host_log_tail_events_for_config;
use piulink_host_core::config::{DerivedPorts, HostConfig, DEFAULT_HTTP_PORT, MAX_PORT, MIN_PORT};
use piulink_host_core::diagnostics::{parse_probe_target, HostDiagnosticsService};
use piulink_host_core::local_access::{LocalAccessClient, WireRequest, WireState};
use piulink_host_core::models::{ComponentState, HostSnapshot};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

pub(super) fn print_port_table(config: &HostConfig) {
    let ports = config.derived_ports();
    cli_println!(
        "Base HTTP port: {} (config: {})",
        ports.http,
        config.host_conf_path().display()
    );
    cli_println!("  TCP {:<5}  HTTPS pairing & control", ports.https);
    cli_println!("  TCP {:<5}  HTTP discovery (/serverinfo)", ports.http);
    cli_println!("  TCP {:<5}  Local admin API (127.0.0.1)", ports.admin);
    cli_println!("  UDP {:<5}  Video stream", ports.video);
    cli_println!("  UDP {:<5}  Input / ENet control", ports.control);
    cli_println!("  UDP {:<5}  Audio stream", ports.audio);
    cli_println!("  TCP/UDP {:<5} RTSP handshake", ports.rtsp);
    cli_println!("  TCP {:<5}  DeviceAccess & Display companion", ports.companion);
    cli_println!("  TCP {:<5}  File transfer", ports.file_transfer);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HealthFinding {
    pub code: String,
    pub severity: &'static str,
    pub summary: String,
    pub suggested_command: String,
}

pub(crate) fn detect_direct_tunnel_present() -> Option<bool> {
    #[cfg(windows)]
    {
        let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
        return Some(dir.join("piulink-direct.exe").is_file());
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub(crate) fn evaluate_health_findings(
    snapshot: &HostSnapshot,
    ports: &DerivedPorts,
    driver_warnings: &[String],
    active_displays: Option<&[DisplaySummary]>,
    local_access_running: Option<bool>,
    direct_tunnel_present: Option<bool>,
) -> (&'static str, Vec<HealthFinding>) {
    let mut findings = Vec::new();

    // 1. Streaming service & discovery endpoint
    if !snapshot.sunshine.is_ready() {
        let sum_lower = snapshot.sunshine.summary.to_ascii_lowercase();
        if snapshot.sunshine.state == ComponentState::NeedsAttention || sum_lower.contains("conflict")
        {
            findings.push(HealthFinding {
                code: "PORT_NOT_LISTENING".to_string(),
                severity: "error",
                summary: snapshot.sunshine.summary.clone(),
                suggested_command: "piulink-host port --json".to_string(),
            });
        } else if sum_lower.contains("not listening") {
            findings.push(HealthFinding {
                code: "PORT_NOT_LISTENING".to_string(),
                severity: "error",
                summary: snapshot.sunshine.summary.clone(),
                suggested_command: "piulink-host service restart --json".to_string(),
            });
        } else if sum_lower.contains("is running") {
            findings.push(HealthFinding {
                code: "ENDPOINT_UNREACHABLE".to_string(),
                severity: "error",
                summary: snapshot.sunshine.summary.clone(),
                suggested_command: "piulink-host service restart --json".to_string(),
            });
        } else {
            findings.push(HealthFinding {
                code: "SERVICE_STOPPED".to_string(),
                severity: "error",
                summary: snapshot.sunshine.summary.clone(),
                suggested_command: "piulink-host service start --json".to_string(),
            });
        }
    }

    if let Some(ep) = &snapshot.sunshine_endpoint {
        if !ep.is_ready()
            && !findings
                .iter()
                .any(|f| f.code == "ENDPOINT_UNREACHABLE" || f.code == "PORT_NOT_LISTENING")
        {
            let ep_lower = ep.summary.to_ascii_lowercase();
            let code = if ep_lower.contains("not listening") {
                "PORT_NOT_LISTENING"
            } else {
                "ENDPOINT_UNREACHABLE"
            };
            let suggested = if ep.state == ComponentState::NeedsAttention
                || ep_lower.contains("conflict")
                || findings.iter().any(|f| f.code == "SERVICE_STOPPED")
            {
                "piulink-host port --json"
            } else {
                "piulink-host service restart --json"
            };
            findings.push(HealthFinding {
                code: code.to_string(),
                severity: "error",
                summary: ep.summary.clone(),
                suggested_command: suggested.to_string(),
            });
        }
    }

    // 2. Firewall / third-party security software (Huorong / 360 / Defender)
    if let Some(fw) = &snapshot.firewall {
        if !fw.is_ready() && fw.state != ComponentState::Unknown {
            let code = fw
                .code
                .as_deref()
                .filter(|c| !c.trim().is_empty())
                .unwrap_or("FIREWALL_NOT_ALLOWED")
                .to_string();
            let detail_part = fw
                .detail
                .as_deref()
                .filter(|d| !d.trim().is_empty())
                .map(|d| format!(" ({d})"))
                .unwrap_or_default();
            let summary = format!(
                "{}{} — 请检查火绒安全 / 360安全卫士 / 腾讯电脑管家 / Windows 防火墙对 piulink-stream-host.exe 与 PiuLink.Host.exe 的入站拦截，确保放行基础串流端口 (TCP {}/{}/{}, UDP {}-{}) 与 Companion 端口 TCP {}。",
                fw.summary,
                detail_part,
                ports.https,
                ports.http,
                ports.rtsp,
                ports.video,
                ports.audio,
                ports.companion
            );
            findings.push(HealthFinding {
                code,
                severity: "warning",
                summary,
                suggested_command: "piulink-host port --json".to_string(),
            });
        }
    }

    // 3. Display readiness (headless without physical monitor or disabled MttVDD)
    if let Some(disp) = &snapshot.display {
        if !disp.is_ready() {
            let code = disp
                .code
                .as_deref()
                .filter(|c| !c.trim().is_empty())
                .unwrap_or("DISPLAY_NOT_READY")
                .to_string();
            let lower = disp.summary.to_ascii_lowercase();
            let suggested = if lower.contains("no piulink virtual display installed")
                || lower.contains("not installed")
            {
                "piulink-host vdev install-vdd --json"
            } else {
                "piulink-host vdev create-vdd --json"
            };
            findings.push(HealthFinding {
                code,
                severity: "error",
                summary: disp.summary.clone(),
                suggested_command: suggested.to_string(),
            });
        } else if disp.summary == "PiuLink virtual display installed"
            && active_displays.is_some_and(|list| list.is_empty())
        {
            findings.push(HealthFinding {
                code: "DISPLAY_NOT_READY".to_string(),
                severity: "warning",
                summary: "No active physical monitor detected and MttVDD virtual display is currently disabled.".to_string(),
                suggested_command: "piulink-host vdev create-vdd --json".to_string(),
            });
        }
    }

    // 4. Persisted virtual driver installation warnings
    if !driver_warnings.is_empty() {
        findings.push(HealthFinding {
            code: "DRIVER_INSTALL_WARNING".to_string(),
            severity: "warning",
            summary: format!(
                "Virtual device setup recorded warning(s): {}",
                driver_warnings.join("; ")
            ),
            suggested_command: "piulink-host vdev status --json".to_string(),
        });
    }

    // 5. Network reachability & Companion pipe check
    if snapshot.lan_addresses.is_empty() && !snapshot.overlay_ready() {
        findings.push(HealthFinding {
            code: "NETWORK_ADDRESS_UNAVAILABLE".to_string(),
            severity: "error",
            summary: "No active LAN IPv4 address or Tailscale overlay IP available.".to_string(),
            suggested_command: "piulink-host check --json".to_string(),
        });
    }
    if local_access_running == Some(false) {
        findings.push(HealthFinding {
            code: "COMPANION_PIPE_OFFLINE".to_string(),
            severity: "warning",
            summary: format!(
                "PiuLink.Host Companion / LocalAccess pipe is not running (TCP {} device pairing & display companion unavailable).",
                ports.companion
            ),
            suggested_command: "piulink-host service status --json".to_string(),
        });
    }
    if direct_tunnel_present == Some(false) {
        findings.push(HealthFinding {
            code: "DIRECT_TUNNEL_BINARY_MISSING".to_string(),
            severity: "error",
            summary: "piulink-direct.exe is missing from the PiuLink Host directory — P2P hole-punching will fail. Check 360/Huorong/Windows Defender quarantine or run the installer with /repair.".to_string(),
            suggested_command: "piulink-host status --json".to_string(),
        });
    }

    let overall_status = if findings.iter().any(|f| f.severity == "error") {
        "unhealthy"
    } else if findings.iter().any(|f| f.severity == "warning") {
        "degraded"
    } else {
        "healthy"
    };
    (overall_status, findings)
}

pub(crate) fn strict_health_exit_code(overall_status: &str, strict_exit: bool) -> u8 {
    if !strict_exit {
        return 0;
    }
    match overall_status {
        "healthy" => 0,
        "degraded" => 4,
        _ => 3,
    }
}

pub(super) fn print_health_verdict(overall_status: &str, findings: &[HealthFinding]) {
    cli_println!("Overall status: {overall_status}");
    if !findings.is_empty() {
        cli_println!("Findings ({}):", findings.len());
        for f in findings {
            cli_println!(
                "  [{}] {}: {} (try: `{}`)",
                f.severity.to_ascii_uppercase(),
                f.code,
                f.summary,
                f.suggested_command
            );
        }
    }
}

pub(crate) struct DoctorReport {
    pub snapshot: HostSnapshot,
    pub overall_status: &'static str,
    pub findings: Vec<HealthFinding>,
    pub payload: serde_json::Value,
}

pub(crate) fn build_doctor_report(
    config: &HostConfig,
    explicit_data_dir: bool,
) -> Result<DoctorReport> {
    let snapshot = HostDiagnosticsService::new(config.clone()).check();
    let ports = config.derived_ports();
    let driver_warnings = load_driver_install_warnings(config, explicit_data_dir);
    let displays = collect_displays();
    let (overall_status, findings) = evaluate_health_findings(
        &snapshot,
        &ports,
        &driver_warnings,
        Some(&displays),
        None,
        detect_direct_tunnel_present(),
    );
    let mut payload = serde_json::to_value(&snapshot)?;
    if let Some(obj) = payload.as_object_mut() {
        obj.insert(
            "overallStatus".to_string(),
            serde_json::Value::String(overall_status.to_string()),
        );
        obj.insert("findings".to_string(), serde_json::to_value(&findings)?);
    }
    Ok(DoctorReport {
        snapshot,
        overall_status,
        findings,
        payload,
    })
}

pub(crate) struct CheckReport {
    pub snapshot: HostSnapshot,
    pub local_access_running: bool,
    pub overall_status: &'static str,
    pub findings: Vec<HealthFinding>,
    pub payload: serde_json::Value,
}

pub(crate) fn build_check_report(
    config: &HostConfig,
    pipe_name: &str,
    explicit_data_dir: bool,
) -> CheckReport {
    let snapshot = HostDiagnosticsService::new(config.clone()).check();
    let ports = config.derived_ports();
    #[cfg(windows)]
    let pipe_status =
        LocalAccessClient::send(pipe_name, &WireRequest::simple("status"), 1500).ok();
    #[cfg(not(windows))]
    let pipe_status: Option<piulink_host_core::local_access::WireReply> = None;
    let local_access_running = pipe_status.as_ref().and_then(|r| r.state.as_ref()).is_some();
    let driver_warnings = load_driver_install_warnings(config, explicit_data_dir);
    let displays = collect_displays();
    let (overall_status, findings) = evaluate_health_findings(
        &snapshot,
        &ports,
        &driver_warnings,
        Some(&displays),
        Some(local_access_running),
        detect_direct_tunnel_present(),
    );
    let payload = serde_json::json!({
        "overallStatus": overall_status,
        "findings": findings,
        "snapshot": snapshot,
        "ports": ports,
        "localAccessRunning": local_access_running,
    });
    CheckReport {
        snapshot,
        local_access_running,
        overall_status,
        findings,
        payload,
    }
}

pub(crate) struct SummaryReport {
    pub snapshot: HostSnapshot,
    pub local_access_running: bool,
    pub state: Option<WireState>,
    pub displays: Vec<DisplaySummary>,
    pub driver_warnings: Vec<String>,
    pub recovery_log: Vec<String>,
    pub stream_log_path: Option<PathBuf>,
    pub stream_lines_len: usize,
    pub stream_summary: StreamLogSummary,
    pub overall_status: &'static str,
    pub findings: Vec<HealthFinding>,
    pub payload: serde_json::Value,
}

pub(super) fn sanitize_wire_state_for_diagnostics(state: &mut WireState) {
    if let Some(link) = state.link.as_deref() {
        state.link = Some(super::config_cmds::redact_invite_link(link));
    }
    if state
        .current_password
        .as_deref()
        .is_some_and(|p| !p.trim().is_empty())
    {
        state.current_password = Some("<redacted>".to_string());
    }
    if !state.temp_password.trim().is_empty() {
        state.temp_password = "<redacted>".to_string();
    }
    if !state.remote_code.trim().is_empty() {
        state.remote_code = "<redacted>".to_string();
    }
}

pub(crate) fn build_summary_report(
    config: &HostConfig,
    pipe_name: &str,
    explicit_data_dir: bool,
) -> SummaryReport {
    let snapshot = HostDiagnosticsService::new(config.clone()).check();
    let ports = config.derived_ports();
    #[cfg(windows)]
    let pipe_status =
        LocalAccessClient::send(pipe_name, &WireRequest::simple("status"), 1500).ok();
    #[cfg(not(windows))]
    let pipe_status: Option<piulink_host_core::local_access::WireReply> = None;
    let mut state = pipe_status.and_then(|r| r.state);
    if let Some(st) = state.as_mut() {
        sanitize_wire_state_for_diagnostics(st);
    }
    let local_access_running = state.is_some();

    let displays = collect_displays();
    let (recovery_log_path, recovery_log) = read_recovery_log_tail(config, 15);
    let driver_warnings = load_driver_install_warnings(config, explicit_data_dir);
    let stream_log_path = locate_stream_log_path(config, explicit_data_dir);
    let stream_lines = stream_log_path
        .as_deref()
        .and_then(|p| read_tail_lines(p, 80).ok())
        .unwrap_or_default();
    let stream_summary = summarize_stream_log_lines(&stream_lines);
    let (overall_status, findings) = evaluate_health_findings(
        &snapshot,
        &ports,
        &driver_warnings,
        Some(&displays),
        Some(local_access_running),
        detect_direct_tunnel_present(),
    );
    let payload = serde_json::json!({
        "overallStatus": overall_status,
        "findings": findings,
        "snapshot": snapshot,
        "ports": ports,
        "localAccessRunning": local_access_running,
        "state": state,
        "displays": displays,
        "driverInstallWarnings": driver_warnings,
        "recoveryLogPath": recovery_log_path.display().to_string(),
        "recoveryLog": recovery_log,
        "streamLog": {
            "path": stream_log_path.as_ref().map(|p| p.display().to_string()),
            "found": stream_log_path.is_some(),
            "parsedLines": stream_lines.len(),
            "summary": stream_summary,
        },
    });
    SummaryReport {
        snapshot,
        local_access_running,
        state,
        displays,
        driver_warnings,
        recovery_log,
        stream_log_path,
        stream_lines_len: stream_lines.len(),
        stream_summary,
        overall_status,
        findings,
        payload,
    }
}

pub(crate) fn build_port_json(config: &HostConfig) -> serde_json::Value {
    serde_json::to_value(config.derived_ports()).unwrap_or_default()
}

pub(super) fn cmd_doctor(args: &mut Vec<String>, as_json: bool, config: &HostConfig, explicit_data_dir: bool) -> Result<u8> {
    let strict_exit = take_bool_flag(args, "--strict-exit");
    if args.len() > 1 {
        return emit_usage_error(
            &format!("Unexpected argument '{}'. Usage: piulink-host doctor [--strict-exit] [--json]", args[1]),
            as_json,
        );
    }
        let report = build_doctor_report(config, explicit_data_dir)?;
    if as_json {
        cli_println!("{}", serde_json::to_string_pretty(&report.payload)?);
    } else {
        print!("{}", HostDiagnosticsService::format_report(&report.snapshot));
        print_health_verdict(report.overall_status, &report.findings);
    }
    Ok(strict_health_exit_code(report.overall_status, strict_exit))
}

pub(super) fn cmd_check(args: &mut Vec<String>, as_json: bool, pipe_name: &str, config: &HostConfig, explicit_data_dir: bool) -> Result<u8> {
    let strict_exit = take_bool_flag(args, "--strict-exit");
    if args.len() > 1 {
        return emit_usage_error(
            &format!("Unexpected argument '{}'. Usage: piulink-host check [--strict-exit] [--json] [--pipe-name <name>]", args[1]),
            as_json,
        );
    }
        let report = build_check_report(config, pipe_name, explicit_data_dir);
    if as_json {
        cli_println!("{}", serde_json::to_string_pretty(&report.payload)?);
    } else {
        print!("{}", HostDiagnosticsService::format_report(&report.snapshot));
        print_port_table(config);
        cli_println!(
            "LocalAccess pipe ({pipe_name}): {}",
            if report.local_access_running {
                "Running"
            } else {
                "Not running"
            }
        );
        print_health_verdict(report.overall_status, &report.findings);
    }
    Ok(strict_health_exit_code(report.overall_status, strict_exit))
}

pub(super) fn cmd_status(as_json: bool, pipe_name: &str, config: &HostConfig) -> Result<u8> {
    #[cfg(windows)]
    {
        let reply = LocalAccessClient::send(
            &pipe_name,
            &WireRequest::simple("status"),
            3000,
        )?;
        if let Some(err) = reply.error {
            bail!("{err}");
        }
        let Some(mut state) = reply.state else {
            bail!("Host returned empty state.");
        };
        sanitize_wire_state_for_diagnostics(&mut state);
        if as_json {
            cli_println!("{}", serde_json::to_string_pretty(&state)?);
        } else {
            cli_println!("Host ready: {}", state.ready);
            cli_println!("Invite enabled: {}", state.enabled);
            cli_println!("Host port: {}", state.host_port);
            cli_println!("Active streams: {}", state.active_stream_count);
            cli_println!("Companion listening: {}", state.companion_listening);
            if let Some(fp) = &state.host_fingerprint {
                cli_println!("Host fingerprint: {fp}");
            }
        }
        Ok(0)
    }
    #[cfg(not(windows))]
    {
        bail!("status requires Windows named pipes.");
    }
}

pub(super) fn cmd_summary(args: &mut Vec<String>, as_json: bool, pipe_name: &str, config: &HostConfig, explicit_data_dir: bool) -> Result<u8> {
    let strict_exit = take_bool_flag(args, "--strict-exit");
    if args.len() > 1 {
        return emit_usage_error(
            &format!("Unexpected argument '{}'. Usage: piulink-host summary [--strict-exit] [--json] [--pipe-name <name>]", args[1]),
            as_json,
        );
    }
        let report = build_summary_report(config, pipe_name, explicit_data_dir);
    if as_json {
        cli_println!("{}", serde_json::to_string_pretty(&report.payload)?);
    } else {
        print!("{}", HostDiagnosticsService::format_report(&report.snapshot));
        if !report.driver_warnings.is_empty() {
            cli_println!("Driver setup warnings ({}):", report.driver_warnings.len());
            for warn in &report.driver_warnings {
                cli_println!("  [WARN] {warn}");
            }
        }
        print_port_table(config);
        cli_println!(
            "LocalAccess pipe ({pipe_name}): {}",
            if report.local_access_running {
                "Running"
            } else {
                "Not running"
            }
        );
        if let Some(st) = &report.state {
            cli_println!(
                "  Host ready: {} | Invite enabled: {} | Active streams: {} | Companion: {}",
                st.ready, st.enabled, st.active_stream_count, st.companion_listening
            );
        }
        print_displays(&report.displays);
        if !report.recovery_log.is_empty() {
            cli_println!(
                "Display recovery log (last {} lines):",
                report.recovery_log.len()
            );
            for line in &report.recovery_log {
                cli_println!("  {line}");
            }
        }
        print_stream_log_summary(
            report.stream_log_path.as_ref(),
            report.stream_lines_len,
            &report.stream_summary,
        );
        print_health_verdict(report.overall_status, &report.findings);
    }
    Ok(strict_health_exit_code(report.overall_status, strict_exit))
}

pub(super) fn cmd_port(as_json: bool, config: &HostConfig) -> Result<u8> {
        if as_json {
        cli_println!("{}", serde_json::to_string_pretty(&config.derived_ports())?);
    } else {
        print_port_table(config);
    }
    Ok(0)
}

pub(super) fn cmd_set_port(args: &[String], as_json: bool, config: &HostConfig) -> Result<u8> {
    let Some(raw) = args.get(1) else {
        bail!("Usage: piulink-host set-port <{MIN_PORT}-{MAX_PORT}|default>");
    };
        let port = if raw.eq_ignore_ascii_case("default") {
        None
    } else {
        let value: u16 = raw.parse()?;
        if !HostConfig::is_valid_base_port(value) {
            bail!("Port must be between {MIN_PORT} and {MAX_PORT}, or 'default'.");
        }
        Some(value)
    };
    config.set_configured_http_port(port)?;
    cli_println!(
        "Saved base port {}.",
        port.unwrap_or(DEFAULT_HTTP_PORT)
    );
    Ok(0)
}

pub(super) fn cmd_probe(args: &[String], as_json: bool, config: &HostConfig) -> Result<u8> {
    let Some(target) = args.get(1) else {
        bail!("Usage: piulink-host probe <host[:port]>");
    };
    if let Err(err) = parse_probe_target(target, DEFAULT_HTTP_PORT) {
        if as_json {
            cli_println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({ "error": err }))?
            );
        } else {
            eprintln!("{err}");
        }
        return Ok(64);
    }
    let report = HostDiagnosticsService::probe_remote(target, Duration::from_secs(3));
    if as_json {
        cli_println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        cli_println!("Target: {}", report.target);
        cli_println!("TCP reachable: {}", report.tcp_reachable);
        cli_println!("/serverinfo OK: {}", report.server_info_ok);
        if let Some(ms) = report.latency_ms {
            cli_println!("Latency: {ms} ms");
        }
        if let Some(err) = &report.error {
            cli_println!("Error: {err}");
        }
    }
    Ok(if report.tcp_reachable { 0 } else { 1 })
}
