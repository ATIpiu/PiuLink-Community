//! CLI subcommand implementation embedded in `PiuLink.Host.exe` (invoked via `--cli`
//! from the thin `piulink-host.exe` console shim).

use anyhow::{bail, Result};
use piulink_host_core::access_authority::DeviceAccessAuthority;
use piulink_host_core::companion::{
    build_host_diagnostics_upload_payload, collect_host_log_tail_events_for_config,
    enumerate_displays, upload_diagnostics_payload, CompanionBounds, CompanionDisplay,
    DEFAULT_DIAGNOSTICS_ENDPOINTS,
};
use piulink_host_core::config::{DerivedPorts, HostConfig, DEFAULT_HTTP_PORT, MAX_PORT, MIN_PORT};
use piulink_host_core::diagnostics::{parse_probe_target, HostDiagnosticsService};
use piulink_host_core::local_access::{LocalAccessClient, WireRequest, WireState, DEFAULT_PIPE_NAME};
use piulink_host_core::models::{ComponentState, HostSnapshot};
use piulink_host_core::recovery::DisplayRecoveryJournal;
use piulink_host_core::shared_text::local_data_dir;
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

const HELP: &str = "\
PiuLink Host CLI for Windows (Pure Rust)

  piulink-host doctor [--strict-exit] [--json]
  piulink-host check [--strict-exit] [--json] [--pipe-name <name>]
  piulink-host status [--json] [--pipe-name <name>]
  piulink-host summary [--strict-exit] [--json] [--pipe-name <name>]
  piulink-host upload-logs [--dry-run] [--yes|-y] [--correlate <receipt_id>] [--description <text>] [--json]
  piulink-host displays [--lines <n>] [--json]
  piulink-host stream-log [--lines <n>] [--json]
  piulink-host lease [status|reset] [--json] [--pipe-name <name>]
  piulink-host prefs [show|set <key> <on|off>] [--json] [--pipe-name <name>]
  piulink-host invite <status|enable|rotate|disable> [--reveal] [--json] [--pipe-name <name>]
  piulink-host devices [list|revoke <fp>|remove <fp>] [--json] [--pipe-name <name>]
  piulink-host approvals [status|approve <id>|reject <id>] [--json] [--pipe-name <name>]
  piulink-host port [--json]
  piulink-host set-port <1024-65514|default>
  piulink-host end-stream [--json] [--pipe-name <name>]
  piulink-host repair-desktop [--json] [--pipe-name <name>]
  piulink-host recover-windows [--json] [--pipe-name <name>]
  piulink-host vdev [status|create-vdd|disable-vdd|install-vdd|install-mic] [--json] [--pipe-name <name>]
  piulink-host service [status|start|stop|restart|refresh] [--json] [--pipe-name <name>]
  piulink-host probe <host[:port]> [--json]
  piulink-host logs [--source <all|stream|host|prelogin|crash|recovery>] [--level <all|warn|error>] [--lines <n>] [--json]
  piulink-host mcp [--pipe-name <name>]
  piulink-host version [--json]
  piulink-host terminal-helper --pipe <name> --token <hex> [--shell <name>] [--cols N] [--rows M]
  piulink-host terminal-attach <id> --pipe <name> --token <hex>
";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DisplaySummary {
    capture_index: u32,
    device_id: String,
    name: String,
    windows_name: String,
    is_primary: bool,
    is_virtual: bool,
    kind: &'static str,
    width: u32,
    height: u32,
    refresh_rate: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    scale_percent: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bounds: Option<CompanionBounds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_output_key: Option<String>,
}

impl From<CompanionDisplay> for DisplaySummary {
    fn from(d: CompanionDisplay) -> Self {
        Self {
            capture_index: d.capture_index,
            device_id: d.device_id,
            name: d.name,
            windows_name: d.windows_name,
            is_primary: d.is_primary,
            is_virtual: d.is_virtual,
            kind: if d.is_virtual { "virtual" } else { "physical" },
            width: d.width,
            height: d.height,
            refresh_rate: d.refresh_rate,
            scale_percent: d.scale_percent,
            bounds: d.bounds,
            session_output_key: d.session_output_key,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StreamLogSummary {
    last_encoder: Option<String>,
    last_capture_route: Option<String>,
    last_mode_update: Option<String>,
    last_bitrate_ack: Option<String>,
    errors: Vec<String>,
    warnings: Vec<String>,
}

fn summarize_stream_log_lines(lines: &[String]) -> StreamLogSummary {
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

fn locate_stream_log_path(config: &HostConfig, explicit_data_dir: bool) -> Option<PathBuf> {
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

fn collect_displays() -> Vec<DisplaySummary> {
    enumerate_displays()
        .into_iter()
        .map(DisplaySummary::from)
        .collect()
}

fn read_recovery_log_tail(config: &HostConfig, max_lines: usize) -> (PathBuf, Vec<String>) {
    let path = config.root_dir.join("display-recovery.log");
    let lines = read_tail_lines(&path, max_lines).unwrap_or_default();
    (path, lines)
}

fn load_driver_install_warnings(config: &HostConfig, explicit_data_dir: bool) -> Vec<String> {
    use piulink_host_core::virtual_devices::VirtualDeviceInstallState;

    let mut candidate_paths = vec![config.root_dir.join("virtual-devices-state.json")];
    if !explicit_data_dir {
        #[cfg(windows)]
        if let Some(pd) = std::env::var_os("ProgramData") {
            let pd_state = PathBuf::from(pd)
                .join("PiuLink")
                .join("virtual-devices-state.json");
            if !candidate_paths.contains(&pd_state) {
                candidate_paths.push(pd_state);
            }
        }
    }

    let mut warnings: Vec<String> = Vec::new();
    for path in candidate_paths {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(state) = serde_json::from_slice::<VirtualDeviceInstallState>(&bytes) else {
            continue;
        };
        for item in [
            state.display_error,
            state.microphone_error,
            state.speaker_error,
            state.last_error,
        ]
        .into_iter()
        .flatten()
        {
            let trimmed = item.trim();
            if !trimmed.is_empty() && !warnings.iter().any(|w| w == trimmed) {
                warnings.push(trimmed.to_string());
            }
        }
    }
    warnings
}

fn parse_lines_arg(
    args: &mut Vec<String>,
    default: usize,
    max: usize,
    as_json: bool,
) -> Result<Option<usize>> {
    match extract_flag_value(args, "--lines")? {
        Some(raw) => match raw.trim().parse::<usize>() {
            Ok(n) if n >= 1 => Ok(Some(n.min(max))),
            _ => {
                let err = format!("Invalid --lines value '{raw}': expected integer >= 1.");
                if as_json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({ "error": err }))?
                    );
                } else {
                    eprintln!("{err}");
                }
                Ok(None)
            }
        },
        None => Ok(Some(default)),
    }
}

fn print_displays(displays: &[DisplaySummary]) {
    if displays.is_empty() {
        println!("Active displays: (none)");
        return;
    }
    println!("Active displays ({}):", displays.len());
    for d in displays {
        let dev = if !d.windows_name.is_empty() {
            d.windows_name.as_str()
        } else {
            d.device_id.as_str()
        };
        let scale = d
            .scale_percent
            .map(|p| format!(" {p}%"))
            .unwrap_or_default();
        let mut tags = Vec::new();
        if d.is_primary {
            tags.push("primary");
        }
        tags.push(d.kind);
        println!(
            "  [{}] {} ({}) {}x{}@{}Hz{} [{}]",
            d.capture_index,
            dev,
            d.name,
            d.width,
            d.height,
            d.refresh_rate,
            scale,
            tags.join(", ")
        );
    }
}

fn print_stream_log_summary(path: Option<&PathBuf>, line_count: usize, summary: &StreamLogSummary) {
    match path {
        Some(p) => println!("Stream log: {} (parsed {} lines)", p.display(), line_count),
        None => {
            println!("Stream log: not found");
            return;
        }
    }
    if let Some(v) = &summary.last_encoder {
        println!("  Last encoder: {v}");
    }
    if let Some(v) = &summary.last_capture_route {
        println!("  Last capture route: {v}");
    }
    if let Some(v) = &summary.last_mode_update {
        println!("  Last mode update: {v}");
    }
    if let Some(v) = &summary.last_bitrate_ack {
        println!("  Last bitrate ACK: {v}");
    }
    println!(
        "  Errors: {} | Warnings: {}",
        summary.errors.len(),
        summary.warnings.len()
    );
    for err in summary.errors.iter().rev().take(5).rev() {
        println!("    [ERR] {err}");
    }
    for warn in summary.warnings.iter().rev().take(5).rev() {
        println!("    [WARN] {warn}");
    }
}

fn extract_flag_value(args: &mut Vec<String>, flag: &str) -> Result<Option<String>> {
    if let Some(idx) = args.iter().position(|a| a.eq_ignore_ascii_case(flag)) {
        args.remove(idx);
        if idx >= args.len() {
            bail!("{flag} requires a value");
        }
        return Ok(Some(args.remove(idx)));
    }
    Ok(None)
}

fn take_bool_flag(args: &mut Vec<String>, flag: &str) -> bool {
    if let Some(idx) = args.iter().position(|a| a.eq_ignore_ascii_case(flag)) {
        args.remove(idx);
        true
    } else {
        false
    }
}

fn print_port_table(config: &HostConfig) {
    let ports = config.derived_ports();
    println!(
        "Base HTTP port: {} (config: {})",
        ports.http,
        config.host_conf_path().display()
    );
    println!("  TCP {:<5}  HTTPS pairing & control", ports.https);
    println!("  TCP {:<5}  HTTP discovery (/serverinfo)", ports.http);
    println!("  TCP {:<5}  Local admin API (127.0.0.1)", ports.admin);
    println!("  UDP {:<5}  Video stream", ports.video);
    println!("  UDP {:<5}  Input / ENet control", ports.control);
    println!("  UDP {:<5}  Audio stream", ports.audio);
    println!("  TCP/UDP {:<5} RTSP handshake", ports.rtsp);
    println!("  TCP {:<5}  DeviceAccess & Display companion", ports.companion);
    println!("  TCP {:<5}  File transfer", ports.file_transfer);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HealthFinding {
    pub code: String,
    pub severity: &'static str,
    pub summary: String,
    pub suggested_command: String,
}

pub(crate) fn evaluate_health_findings(
    snapshot: &HostSnapshot,
    ports: &DerivedPorts,
    driver_warnings: &[String],
    active_displays: Option<&[DisplaySummary]>,
    local_access_running: Option<bool>,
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

fn print_health_verdict(overall_status: &str, findings: &[HealthFinding]) {
    println!("Overall status: {overall_status}");
    if !findings.is_empty() {
        println!("Findings ({}):", findings.len());
        for f in findings {
            println!(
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
    let state = pipe_status.and_then(|r| r.state);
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

pub(crate) fn build_displays_json(config: &HostConfig, max_lines: usize) -> serde_json::Value {
    let displays = collect_displays();
    let (recovery_log_path, recovery_log) = read_recovery_log_tail(config, max_lines);
    serde_json::json!({
        "displays": displays,
        "recoveryLogPath": recovery_log_path.display().to_string(),
        "recoveryLog": recovery_log,
    })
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
        "path": path.as_ref().map(|p| p.display().to_string()),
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
        if let Ok(tail_lines) = read_tail_lines(&path, max_lines) {
            for line in tail_lines {
                let lvl = classify_host_log_level(&line, &source_label);
                let keep = match level_filter {
                    "error" => lvl == "error",
                    "warn" | "warning" => lvl == "error" || lvl == "warn",
                    _ => true,
                };
                if keep {
                    entries.push(serde_json::json!({
                        "source": source_label,
                        "level": lvl,
                        "line": line,
                    }));
                }
            }
        }
    }
    Ok(entries)
}

pub(crate) fn build_vdev_status_json(
    config: &HostConfig,
    pipe_name: &str,
    explicit_data_dir: bool,
) -> serde_json::Value {
    #[cfg(windows)]
    let pipe_reply =
        LocalAccessClient::send(pipe_name, &WireRequest::simple("virtualDevices"), 1500).ok();
    #[cfg(not(windows))]
    let pipe_reply: Option<piulink_host_core::local_access::WireReply> = None;

    let local_access_running = pipe_reply.as_ref().and_then(|r| r.state.as_ref()).is_some();
    let status = pipe_reply
        .and_then(|r| r.virtual_devices)
        .unwrap_or_else(|| piulink_host_core::virtual_devices::VirtualDeviceManager::default().probe());
    let warnings = load_driver_install_warnings(config, explicit_data_dir);
    serde_json::json!({
        "localAccessRunning": local_access_running,
        "virtualDevices": status,
        "driverInstallWarnings": warnings,
    })
}

pub(crate) fn build_port_json(config: &HostConfig) -> serde_json::Value {
    serde_json::to_value(config.derived_ports()).unwrap_or_default()
}

fn emit_usage_error(msg: &str, as_json: bool) -> Result<u8> {
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "error": msg }))?
        );
    } else {
        eprintln!("{msg}");
    }
    Ok(64)
}

fn canonical_pref_key(raw: &str) -> Option<&'static str> {
    let normalized: String = raw
        .trim()
        .chars()
        .filter(|c| *c != '-' && *c != '_')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match normalized.as_str() {
        "autostart" => Some("autoStart"),
        "silentstart" => Some("silentStart"),
        "recoverwindows" => Some("recoverWindows"),
        "sessionguardian" => Some("sessionGuardian"),
        "autounlockenabled" | "autounlock" | "autounlockagent" => Some("autoUnlockEnabled"),
        "exclusivedisplay" => Some("exclusiveDisplay"),
        "smartdisplay" => Some("smartDisplay"),
        "staticlowhz" => Some("staticLowHz"),
        "public" | "publicenabled" => Some("public"),
        _ => None,
    }
}

fn parse_bool_toggle(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" | "enable" | "enabled" => Some(true),
        "off" | "false" | "0" | "no" | "disable" | "disabled" => Some(false),
        _ => None,
    }
}

fn prefs_json_from_wire_state(st: &WireState) -> serde_json::Value {
    serde_json::json!({
        "autoStart": st.auto_start,
        "silentStart": st.silent_start,
        "recoverWindows": st.recover_windows,
        "sessionGuardian": st.session_guardian,
        "autoUnlockEnabled": st.auto_unlock_enabled,
        "exclusiveDisplay": st.exclusive_display,
        "smartDisplay": st.smart_display,
        "staticLowHz": st.static_low_hz,
        "public": st.public_enabled,
    })
}

fn prefs_json_from_config(p: &piulink_host_core::config::HostPreferences) -> serde_json::Value {
    serde_json::json!({
        "autoStart": p.auto_start,
        "silentStart": p.silent_start,
        "recoverWindows": p.recover_windows,
        "sessionGuardian": p.session_guardian,
        "autoUnlockEnabled": p.auto_unlock_enabled,
        "exclusiveDisplay": p.exclusive_display,
        "smartDisplay": p.smart_display,
        "staticLowHz": p.static_low_hz,
        "public": p.public_enabled,
    })
}

fn redact_invite_link(link: &str) -> String {
    match link.split_once('#') {
        Some((prefix, _)) => format!("{prefix}#<redacted>"),
        None => "<redacted>".to_string(),
    }
}

#[cfg(windows)]
fn is_stdin_console_tty() -> bool {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE};

    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return false;
    }
    let mut mode = 0u32;
    unsafe { GetConsoleMode(handle, &mut mode) != 0 }
}

#[cfg(not(windows))]
fn is_stdin_console_tty() -> bool {
    false
}

fn run_inner(raw_args: &[String], stdin_is_tty: bool) -> Result<u8> {
    let mut args: Vec<String> = raw_args.to_vec();
    let as_json = take_bool_flag(&mut args, "--json");
    let pipe_name = extract_flag_value(&mut args, "--pipe-name")?
        .unwrap_or_else(|| DEFAULT_PIPE_NAME.to_string());
    let data_dir = extract_flag_value(&mut args, "--data-dir")?.map(std::path::PathBuf::from);
    let explicit_data_dir = data_dir.is_some();
    let make_config = || match &data_dir {
        Some(dir) => HostConfig::new(dir.clone()),
        None => HostConfig::default(),
    };

    let cmd = args.first().map(String::as_str).unwrap_or("doctor");
    match cmd {
        "-h" | "--help" | "help" => {
            println!("{HELP}");
            Ok(0)
        }
        "version" | "--version" | "-V" => {
            let ver = env!("CARGO_PKG_VERSION");
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "name": "piulink-host",
                        "version": ver,
                        "platform": std::env::consts::OS,
                        "arch": std::env::consts::ARCH,
                    }))?
                );
            } else {
                println!(
                    "piulink-host {ver} ({}/{})",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                );
            }
            Ok(0)
        }
        "doctor" => {
            let strict_exit = take_bool_flag(&mut args, "--strict-exit");
            if args.len() > 1 {
                return emit_usage_error(
                    &format!("Unexpected argument '{}'. Usage: piulink-host doctor [--strict-exit] [--json]", args[1]),
                    as_json,
                );
            }
            let config = make_config();
            let report = build_doctor_report(&config, explicit_data_dir)?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&report.payload)?);
            } else {
                print!("{}", HostDiagnosticsService::format_report(&report.snapshot));
                print_health_verdict(report.overall_status, &report.findings);
            }
            Ok(strict_health_exit_code(report.overall_status, strict_exit))
        }
        "check" => {
            let strict_exit = take_bool_flag(&mut args, "--strict-exit");
            if args.len() > 1 {
                return emit_usage_error(
                    &format!("Unexpected argument '{}'. Usage: piulink-host check [--strict-exit] [--json] [--pipe-name <name>]", args[1]),
                    as_json,
                );
            }
            let config = make_config();
            let report = build_check_report(&config, &pipe_name, explicit_data_dir);
            if as_json {
                println!("{}", serde_json::to_string_pretty(&report.payload)?);
            } else {
                print!("{}", HostDiagnosticsService::format_report(&report.snapshot));
                print_port_table(&config);
                println!(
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
        "status" => {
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
                let Some(state) = reply.state else {
                    bail!("Host returned empty state.");
                };
                if as_json {
                    println!("{}", serde_json::to_string_pretty(&state)?);
                } else {
                    println!("Host ready: {}", state.ready);
                    println!("Invite enabled: {}", state.enabled);
                    println!("Host port: {}", state.host_port);
                    println!("Active streams: {}", state.active_stream_count);
                    println!("Companion listening: {}", state.companion_listening);
                    if let Some(fp) = &state.host_fingerprint {
                        println!("Host fingerprint: {fp}");
                    }
                }
                Ok(0)
            }
            #[cfg(not(windows))]
            {
                bail!("status requires Windows named pipes.");
            }
        }
        "port" => {
            let config = make_config();
            if as_json {
                println!("{}", serde_json::to_string_pretty(&config.derived_ports())?);
            } else {
                print_port_table(&config);
            }
            Ok(0)
        }
        "set-port" => {
            let Some(raw) = args.get(1) else {
                bail!("Usage: piulink-host set-port <{MIN_PORT}-{MAX_PORT}|default>");
            };
            let config = make_config();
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
            println!(
                "Saved base port {}.",
                port.unwrap_or(DEFAULT_HTTP_PORT)
            );
            Ok(0)
        }
        "end-stream" => {
            #[cfg(windows)]
            {
                let mut req = WireRequest::simple("hostAction");
                req.action_name = Some("endStream".to_string());
                let reply = LocalAccessClient::send(&pipe_name, &req, 3000)?;
                if let Some(err) = reply.error {
                    bail!("{err}");
                }
                let msg = reply
                    .action_message
                    .unwrap_or_else(|| "Streaming application closed.".to_string());
                if as_json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "ok": true,
                            "message": msg,
                        }))?
                    );
                } else if msg.to_ascii_lowercase().contains("closed") {
                    println!("{msg}");
                } else {
                    println!("Streaming application closed ({msg})");
                }
                Ok(0)
            }
            #[cfg(not(windows))]
            {
                bail!("end-stream requires Windows named pipes.");
            }
        }
        "repair-desktop" => {
            #[cfg(windows)]
            {
                let mut req = WireRequest::simple("hostAction");
                req.action_name = Some("repairDesktop".to_string());
                if let Ok(reply) = LocalAccessClient::send(&pipe_name, &req, 1500) {
                    if let Some(err) = reply.error {
                        if as_json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": false,
                                    "error": err,
                                }))?
                            );
                        } else {
                            eprintln!("{err}");
                        }
                        return Ok(1);
                    }
                    let msg = reply.action_message.unwrap_or_else(|| {
                        "Desktop recovery complete (via running Host).".to_string()
                    });
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "ok": true,
                                "via": "localAccess",
                                "message": msg,
                            }))?
                        );
                    } else {
                        println!("{msg}");
                    }
                    return Ok(0);
                }
            }
            let config = make_config();
            let report = DisplayRecoveryJournal::new(config.root_dir.join("display-recovery.json"))
                .repair_desktop()?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "ok": report.succeeded,
                        "via": "journal",
                        "message": report.message,
                    }))?
                );
            } else {
                println!("{}", report.message);
            }
            if !report.succeeded {
                return Ok(1);
            }
            Ok(0)
        }
        "recover-windows" => {
            #[cfg(windows)]
            {
                let mut req = WireRequest::simple("hostAction");
                req.action_name = Some("recoverWindows".to_string());
                if let Ok(reply) = LocalAccessClient::send(&pipe_name, &req, 2500) {
                    if let Some(err) = reply.error {
                        if as_json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": false,
                                    "error": err,
                                }))?
                            );
                        } else {
                            eprintln!("{err}");
                        }
                        return Ok(1);
                    }
                    let msg = reply.action_message.unwrap_or_else(|| {
                        "Window recovery complete (via running Host).".to_string()
                    });
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "ok": true,
                                "via": "localAccess",
                                "message": msg,
                            }))?
                        );
                    } else {
                        println!("{msg}");
                    }
                    return Ok(0);
                }
            }
            let config = make_config();
            let report = DisplayRecoveryJournal::new(config.root_dir.join("display-recovery.json"))
                .repair_desktop()?;
            if !report.succeeded {
                if as_json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "ok": false,
                            "via": "offline",
                            "error": report.message,
                        }))?
                    );
                } else {
                    eprintln!("{}", report.message);
                }
                return Ok(1);
            }
            let moved = piulink_host_core::display_topology::gather_windows_to_primary();
            let msg = format!(
                "{} Recovered {moved} window(s) onto the primary display.",
                report.message
            );
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "ok": true,
                        "via": "offline",
                        "movedWindows": moved,
                        "message": msg,
                    }))?
                );
            } else {
                println!("{msg}");
            }
            Ok(0)
        }
        "vdev" => {
            let action = args.get(1).map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "status".to_string());
            if args.len() > 2 {
                bail!("Usage: piulink-host vdev [status|create-vdd|disable-vdd|install-vdd|install-mic] [--json]");
            }
            let config = make_config();
            match action.as_str() {
                "status" => {
                    #[cfg(windows)]
                    let pipe_reply = LocalAccessClient::send(
                        &pipe_name,
                        &WireRequest::simple("virtualDevices"),
                        1500,
                    )
                    .ok();
                    #[cfg(not(windows))]
                    let pipe_reply: Option<piulink_host_core::local_access::WireReply> = None;

                    let local_access_running = pipe_reply.as_ref().and_then(|r| r.state.as_ref()).is_some();
                    let status = pipe_reply
                        .and_then(|r| r.virtual_devices)
                        .unwrap_or_else(|| {
                            piulink_host_core::virtual_devices::VirtualDeviceManager::default()
                                .probe()
                        });
                    let warnings = load_driver_install_warnings(&config, data_dir.is_some());
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "localAccessRunning": local_access_running,
                                "virtualDevices": status,
                                "driverInstallWarnings": warnings,
                            }))?
                        );
                    } else {
                        println!(
                            "Virtual Display (MttVDD): installed={} enabled={} ({})",
                            status.vdd_installed, status.vdd_enabled, status.vdd_status
                        );
                        println!(
                            "Virtual Microphone: ready={} package={} ({})",
                            status.mic_ready, status.mic_has_package, status.mic_status
                        );
                        println!(
                            "Virtual Speaker: ready={} | ViGEmBus: installed={}",
                            status.speaker_ready, status.vigembus_installed
                        );
                        for w in &warnings {
                            println!("  [WARN] {w}");
                        }
                    }
                    Ok(0)
                }
                "create-vdd" | "disable-vdd" | "install-vdd" | "install-mic" => {
                    #[cfg(windows)]
                    {
                        let action_name = match action.as_str() {
                            "create-vdd" => "createVdd",
                            "disable-vdd" => "disableVdd",
                            "install-vdd" => "wingetVdd",
                            "install-mic" => "installMic",
                            _ => unreachable!(),
                        };
                        let mut req = WireRequest::simple("hostAction");
                        req.action_name = Some(action_name.to_string());
                        let reply = LocalAccessClient::send(&pipe_name, &req, 20_000)?;
                        if let Some(err) = reply.error {
                            bail!("{err}");
                        }
                        let msg = reply
                            .action_message
                            .unwrap_or_else(|| format!("Completed {action}."));
                        if as_json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": true,
                                    "action": action,
                                    "message": msg,
                                }))?
                            );
                        } else {
                            println!("{msg}");
                        }
                        Ok(0)
                    }
                    #[cfg(not(windows))]
                    {
                        bail!("vdev actions require Windows.");
                    }
                }
                _ => {
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "error": format!("Invalid vdev action '{action}'. Expected status|create-vdd|disable-vdd|install-vdd|install-mic.")
                            }))?
                        );
                    } else {
                        eprintln!("Invalid vdev action '{action}'. Expected status|create-vdd|disable-vdd|install-vdd|install-mic.");
                    }
                    Ok(64)
                }
            }
        }
        "service" => {
            let action = args.get(1).map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "status".to_string());
            if args.len() > 2 {
                bail!("Usage: piulink-host service [status|start|stop|restart|refresh] [--json]");
            }
            let svc_name = piulink_host_core::service_control::RUST_STREAM_SERVICE_NAME;
            let config = make_config();
            match action.as_str() {
                "status" => {
                    let scm = piulink_host_core::service_control::query_service_status(svc_name);
                    #[cfg(windows)]
                    let pipe_state = LocalAccessClient::send(
                        &pipe_name,
                        &WireRequest::simple("status"),
                        1500,
                    )
                    .ok()
                    .and_then(|r| r.state);
                    #[cfg(not(windows))]
                    let pipe_state: Option<piulink_host_core::local_access::WireState> = None;

                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "service": scm,
                                "localAccessRunning": pipe_state.is_some(),
                                "hostReady": pipe_state.as_ref().map(|s| s.ready),
                                "activeStreams": pipe_state.as_ref().map(|s| s.active_stream_count),
                            }))?
                        );
                    } else {
                        println!(
                            "Service {}: installed={} state={:?} pid={:?} | LocalAccess={}",
                            scm.service_name,
                            scm.installed,
                            scm.state,
                            scm.pid,
                            if pipe_state.is_some() { "Running" } else { "Not running" }
                        );
                    }
                    Ok(0)
                }
                "start" | "stop" | "restart" | "refresh" => {
                    #[cfg(windows)]
                    {
                        let wire_action = match action.as_str() {
                            "start" => "start",
                            "stop" => "stop",
                            "restart" => "restartEngine",
                            "refresh" => "refreshStatus",
                            _ => unreachable!(),
                        };
                        let mut req = WireRequest::simple("hostAction");
                        req.action_name = Some(wire_action.to_string());
                        if let Ok(reply) = LocalAccessClient::send(&pipe_name, &req, 15_000) {
                            if let Some(err) = reply.error {
                                bail!("{err}");
                            }
                            let msg = reply
                                .action_message
                                .unwrap_or_else(|| format!("Service action '{action}' completed."));
                            let scm =
                                piulink_host_core::service_control::query_service_status(svc_name);
                            if as_json {
                                println!(
                                    "{}",
                                    serde_json::to_string_pretty(&serde_json::json!({
                                        "ok": true,
                                        "via": "localAccess",
                                        "action": action,
                                        "message": msg,
                                        "service": scm,
                                    }))?
                                );
                            } else {
                                println!("{msg}");
                            }
                            return Ok(0);
                        }
                        if action == "refresh" {
                            bail!("Host UI / LocalAccess pipe is not running.");
                        }
                        let port = config.get_configured_http_port();
                        let scm = match action.as_str() {
                            "start" => piulink_host_core::service_control::start_service_with_fallback(
                                svc_name,
                                Some(port),
                            )?,
                            "stop" => {
                                piulink_host_core::service_control::stop_service_with_fallback(
                                    svc_name,
                                )?
                            }
                            "restart" => {
                                piulink_host_core::service_control::restart_service_with_fallback(
                                    svc_name,
                                    Some(port),
                                )?
                            }
                            _ => unreachable!(),
                        };
                        let msg = format!("Service {svc_name} action '{action}' finished ({:?}).", scm.state);
                        if as_json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": true,
                                    "via": "scm",
                                    "action": action,
                                    "message": msg,
                                    "service": scm,
                                }))?
                            );
                        } else {
                            println!("{msg}");
                        }
                        Ok(0)
                    }
                    #[cfg(not(windows))]
                    {
                        bail!("service control requires Windows.");
                    }
                }
                _ => {
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "error": format!("Invalid service action '{action}'. Expected status|start|stop|restart|refresh.")
                            }))?
                        );
                    } else {
                        eprintln!("Invalid service action '{action}'. Expected status|start|stop|restart|refresh.");
                    }
                    Ok(64)
                }
            }
        }
        "probe" => {
            let Some(target) = args.get(1) else {
                bail!("Usage: piulink-host probe <host[:port]>");
            };
            if let Err(err) = parse_probe_target(target, DEFAULT_HTTP_PORT) {
                if as_json {
                    println!(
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
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("Target: {}", report.target);
                println!("TCP reachable: {}", report.tcp_reachable);
                println!("/serverinfo OK: {}", report.server_info_ok);
                if let Some(ms) = report.latency_ms {
                    println!("Latency: {ms} ms");
                }
                if let Some(err) = &report.error {
                    println!("Error: {err}");
                }
            }
            Ok(if report.tcp_reachable { 0 } else { 1 })
        }
        "displays" => {
            let Some(max_lines) = parse_lines_arg(&mut args, 20, 200, as_json)? else {
                return Ok(64);
            };
            let config = make_config();
            let displays = collect_displays();
            let (recovery_log_path, recovery_log) = read_recovery_log_tail(&config, max_lines);
            if as_json {
                let payload = serde_json::json!({
                    "displays": displays,
                    "recoveryLogPath": recovery_log_path.display().to_string(),
                    "recoveryLog": recovery_log,
                });
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                print_displays(&displays);
                if recovery_log.is_empty() {
                    println!(
                        "Display recovery log ({}): (no entries)",
                        recovery_log_path.display()
                    );
                } else {
                    println!(
                        "Display recovery log ({}, last {} lines):",
                        recovery_log_path.display(),
                        recovery_log.len()
                    );
                    for line in &recovery_log {
                        println!("  {line}");
                    }
                }
            }
            Ok(0)
        }
        "stream-log" => {
            let Some(max_lines) = parse_lines_arg(&mut args, 60, 300, as_json)? else {
                return Ok(64);
            };
            let config = make_config();
            let path = locate_stream_log_path(&config, data_dir.is_some());
            let lines = path
                .as_deref()
                .and_then(|p| read_tail_lines(p, max_lines).ok())
                .unwrap_or_default();
            let summary = summarize_stream_log_lines(&lines);
            if as_json {
                let payload = serde_json::json!({
                    "path": path.as_ref().map(|p| p.display().to_string()),
                    "found": path.is_some(),
                    "lineCount": lines.len(),
                    "summary": summary,
                    "lines": lines,
                });
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                print_stream_log_summary(path.as_ref(), lines.len(), &summary);
                if !lines.is_empty() {
                    println!("--- tail ({} lines) ---", lines.len());
                    for line in &lines {
                        println!("{line}");
                    }
                }
            }
            Ok(0)
        }
        "summary" => {
            let strict_exit = take_bool_flag(&mut args, "--strict-exit");
            if args.len() > 1 {
                return emit_usage_error(
                    &format!("Unexpected argument '{}'. Usage: piulink-host summary [--strict-exit] [--json] [--pipe-name <name>]", args[1]),
                    as_json,
                );
            }
            let config = make_config();
            let report = build_summary_report(&config, &pipe_name, explicit_data_dir);
            if as_json {
                println!("{}", serde_json::to_string_pretty(&report.payload)?);
            } else {
                print!("{}", HostDiagnosticsService::format_report(&report.snapshot));
                if !report.driver_warnings.is_empty() {
                    println!("Driver setup warnings ({}):", report.driver_warnings.len());
                    for warn in &report.driver_warnings {
                        println!("  [WARN] {warn}");
                    }
                }
                print_port_table(&config);
                println!(
                    "LocalAccess pipe ({pipe_name}): {}",
                    if report.local_access_running {
                        "Running"
                    } else {
                        "Not running"
                    }
                );
                if let Some(st) = &report.state {
                    println!(
                        "  Host ready: {} | Invite enabled: {} | Active streams: {} | Companion: {}",
                        st.ready, st.enabled, st.active_stream_count, st.companion_listening
                    );
                }
                print_displays(&report.displays);
                if !report.recovery_log.is_empty() {
                    println!(
                        "Display recovery log (last {} lines):",
                        report.recovery_log.len()
                    );
                    for line in &report.recovery_log {
                        println!("  {line}");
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
        "logs" => {
            let source_filter = extract_flag_value(&mut args, "--source")?
                .unwrap_or_else(|| "all".to_string())
                .to_ascii_lowercase();
            let level_filter = extract_flag_value(&mut args, "--level")?
                .unwrap_or_else(|| "all".to_string())
                .to_ascii_lowercase();
            let Some(max_lines) = parse_lines_arg(&mut args, 50, 500, as_json)? else {
                return Ok(64);
            };
            if args.len() > 1 {
                return emit_usage_error(
                    &format!("Unexpected argument '{}'. Run `piulink-host --help`.", args[1]),
                    as_json,
                );
            }
            let config = make_config();
            let entries = match build_logs_entries(
                &config,
                explicit_data_dir,
                &source_filter,
                &level_filter,
                max_lines,
            ) {
                Ok(list) => list,
                Err(err) => return emit_usage_error(&err, as_json),
            };
            if as_json {
                println!("{}", serde_json::to_string_pretty(&entries)?);
            } else if entries.is_empty() {
                println!(
                    "No matching Host log entries found (source={source_filter}, level={level_filter})."
                );
            } else {
                for item in &entries {
                    let src = item.get("source").and_then(|v| v.as_str()).unwrap_or("log");
                    let lvl = item.get("level").and_then(|v| v.as_str()).unwrap_or("info");
                    let line = item.get("line").and_then(|v| v.as_str()).unwrap_or("");
                    println!("[{src}][{lvl}] {line}");
                }
            }
            Ok(0)
        }
        "upload-logs" => {
            let dry_run = take_bool_flag(&mut args, "--dry-run");
            let assume_yes = take_bool_flag(&mut args, "--yes") || take_bool_flag(&mut args, "-y");
            let correlate = extract_flag_value(&mut args, "--correlate")?;
            let desc_long = extract_flag_value(&mut args, "--description")?;
            let desc_short = extract_flag_value(&mut args, "-d")?;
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

            let config = make_config();
            let now_sec = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(1_700_000_000);
            let snapshot = HostDiagnosticsService::new(config.clone()).check();
            let log_events =
                collect_host_log_tail_events_for_config(&config, explicit_data_dir, now_sec);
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
                    println!(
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
                    println!("Local dry-run preview (zero network traffic):");
                    println!("{pretty_payload}");
                }
                return Ok(0);
            }

            if !assume_yes {
                if !stdin_is_tty {
                    let msg = "User confirmation required before uploading diagnostic logs. Present the sanitized payload preview to the user, then re-run with `--yes` after explicit user approval.";
                    if as_json {
                        println!(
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
                        println!(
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
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "uploaded": true,
                        "receipt": receipt,
                        "platform": "windows-host",
                        "correlate": correlate,
                    }))?
                );
            } else {
                println!("Uploaded PiuLink Host diagnostic report. Receipt ID: {receipt}");
            }
            Ok(0)
        }
        "lease" => {
            let sub = args
                .get(1)
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| "status".to_string());
            if args.len() > 2 {
                return emit_usage_error(
                    "Usage: piulink-host lease [status|reset] [--json]",
                    as_json,
                );
            }
            let config = make_config();
            let ports = config.derived_ports();
            let journal_path = config.root_dir.join("display-recovery.json");
            let persistence_path = config.root_dir.join("display_device.state");
            let journal = DisplayRecoveryJournal::new(journal_path.clone());

            match sub.as_str() {
                "status" => {
                    let pending = journal.load_pending();
                    let persistence_exists = persistence_path.is_file();
                    let stream_state =
                        piulink_host_core::stream_admin::get_stream_state_on_port(ports.admin, None)
                            .ok();
                    let (recovery_log_path, recovery_log) = read_recovery_log_tail(&config, 15);
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "pendingRecovery": pending.is_some(),
                                "recoveryJournalPath": journal_path.display().to_string(),
                                "recoveryEntry": pending,
                                "displayPersistenceExists": persistence_exists,
                                "displayPersistencePath": persistence_path.display().to_string(),
                                "streamAdminReachable": stream_state.is_some(),
                                "activeStreams": stream_state.as_ref().map(|s| s.active_streams),
                                "launchPending": stream_state.as_ref().map(|s| s.launch_pending),
                                "displayPrepared": stream_state.as_ref().map(|s| s.display_prepared),
                                "recoveryLogPath": recovery_log_path.display().to_string(),
                                "recoveryLog": recovery_log,
                            }))?
                        );
                    } else {
                        println!(
                            "Pending display recovery journal: {} ({})",
                            pending.is_some(),
                            journal_path.display()
                        );
                        println!(
                            "Persisted display device lease state: {} ({})",
                            persistence_exists,
                            persistence_path.display()
                        );
                        if let Some(st) = &stream_state {
                            println!(
                                "Stream engine state: activeStreams={} launchPending={} displayPrepared={}",
                                st.active_streams, st.launch_pending, st.display_prepared
                            );
                        }
                    }
                    Ok(0)
                }
                "reset" => {
                    let admin_reset_ok =
                        piulink_host_core::stream_admin::reset_display_device_persistence(
                            Some(ports.admin),
                            None,
                        )
                        .unwrap_or(false);
                    let mut offline_persistence_cleared = false;
                    if persistence_path.is_file() {
                        offline_persistence_cleared = std::fs::remove_file(&persistence_path).is_ok();
                    }

                    let mut via = "journal";
                    let mut repair_ok = true;
                    let mut repair_msg = String::new();
                    #[cfg(windows)]
                    {
                        let mut req = WireRequest::simple("hostAction");
                        req.action_name = Some("repairDesktop".to_string());
                        if let Ok(reply) = LocalAccessClient::send(&pipe_name, &req, 2500) {
                            via = "localAccess";
                            if let Some(err) = reply.error {
                                repair_ok = false;
                                repair_msg = err;
                            } else {
                                repair_msg = reply.action_message.unwrap_or_else(|| {
                                    "Desktop recovery complete (via running Host).".to_string()
                                });
                            }
                        }
                    }
                    if via == "journal" {
                        let report = journal.repair_desktop()?;
                        repair_ok = report.succeeded;
                        repair_msg = report.message;
                    }

                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "ok": repair_ok,
                                "via": via,
                                "adminPersistenceReset": admin_reset_ok,
                                "offlinePersistenceCleared": offline_persistence_cleared,
                                "message": repair_msg,
                            }))?
                        );
                    } else if repair_ok {
                        println!(
                            "{repair_msg} (adminPersistenceReset={admin_reset_ok}, offlinePersistenceCleared={offline_persistence_cleared})"
                        );
                    } else {
                        eprintln!("{repair_msg}");
                    }
                    Ok(if repair_ok { 0 } else { 1 })
                }
                _ => emit_usage_error(
                    &format!("Invalid lease action '{sub}'. Expected status|reset."),
                    as_json,
                ),
            }
        }
        "prefs" => {
            let sub = args
                .get(1)
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| "show".to_string());
            let config = make_config();
            match sub.as_str() {
                "show" => {
                    if args.len() > 2 {
                        return emit_usage_error(
                            "Usage: piulink-host prefs [show|set <key> <on|off>] [--json]",
                            as_json,
                        );
                    }
                    #[cfg(windows)]
                    let pipe_state = LocalAccessClient::send(
                        &pipe_name,
                        &WireRequest::simple("status"),
                        1500,
                    )
                    .ok()
                    .and_then(|r| r.state);
                    #[cfg(not(windows))]
                    let pipe_state: Option<WireState> = None;

                    let (via, prefs_val) = match pipe_state {
                        Some(ref st) => ("localAccess", prefs_json_from_wire_state(st)),
                        None => ("config", prefs_json_from_config(&config.load_preferences())),
                    };
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "via": via,
                                "preferences": prefs_val,
                            }))?
                        );
                    } else {
                        println!("Host preferences ({via}):");
                        if let Some(obj) = prefs_val.as_object() {
                            for (k, v) in obj {
                                println!("  {k:<18} = {}", if v.as_bool() == Some(true) { "on" } else { "off" });
                            }
                        }
                    }
                    Ok(0)
                }
                "set" => {
                    if args.len() != 4 {
                        return emit_usage_error(
                            "Usage: piulink-host prefs set <autoStart|silentStart|recoverWindows|sessionGuardian|autoUnlockEnabled|exclusiveDisplay|smartDisplay|staticLowHz|public> <on|off> [--json]",
                            as_json,
                        );
                    }
                    let Some(key) = canonical_pref_key(&args[2]) else {
                        return emit_usage_error(
                            &format!(
                                "Unknown preference '{}'. Expected one of: autoStart, silentStart, recoverWindows, sessionGuardian, autoUnlockEnabled, exclusiveDisplay, smartDisplay, staticLowHz, public.",
                                args[2]
                            ),
                            as_json,
                        );
                    };
                    let Some(val) = parse_bool_toggle(&args[3]) else {
                        return emit_usage_error(
                            &format!("Invalid boolean value '{}': expected on|off (or true|false).", args[3]),
                            as_json,
                        );
                    };

                    #[cfg(windows)]
                    {
                        let req = if key == "public" {
                            let mut r = WireRequest::simple("setPublic");
                            r.public_enabled = Some(val);
                            r
                        } else {
                            let mut r = WireRequest::simple("setHostPref");
                            r.pref_name = Some(key.to_string());
                            r.pref_value = Some(val);
                            r
                        };
                        if let Ok(reply) = LocalAccessClient::send(&pipe_name, &req, 3000) {
                            if let Some(err) = reply.error {
                                bail!("{err}");
                            }
                            let Some(st) = reply.state else {
                                bail!("Host returned empty state.");
                            };
                            let prefs_val = prefs_json_from_wire_state(&st);
                            if as_json {
                                println!(
                                    "{}",
                                    serde_json::to_string_pretty(&serde_json::json!({
                                        "ok": true,
                                        "via": "localAccess",
                                        "key": key,
                                        "value": val,
                                        "preferences": prefs_val,
                                    }))?
                                );
                            } else {
                                println!("Updated {key} = {} (via localAccess).", if val { "on" } else { "off" });
                            }
                            return Ok(0);
                        }
                    }

                    // Offline config fallback when LocalAccess daemon is not running
                    if key == "public" && val {
                        let auth = DeviceAccessAuthority::open(config.root_dir.join("device-access.json"))?;
                        if !auth.has_password() {
                            bail!("Host password is required for this operation.");
                        }
                    }
                    let mut prefs = config.load_preferences();
                    match key {
                        "autoStart" => prefs.auto_start = val,
                        "silentStart" => prefs.silent_start = val,
                        "recoverWindows" => prefs.recover_windows = val,
                        "sessionGuardian" => prefs.session_guardian = val,
                        "autoUnlockEnabled" => prefs.auto_unlock_enabled = val,
                        "exclusiveDisplay" => prefs.exclusive_display = val,
                        "smartDisplay" => prefs.smart_display = val,
                        "staticLowHz" => prefs.static_low_hz = val,
                        "public" => prefs.public_enabled = val,
                        _ => unreachable!(),
                    }
                    config.save_preferences(&prefs)?;
                    let prefs_val = prefs_json_from_config(&prefs);
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "ok": true,
                                "via": "config",
                                "key": key,
                                "value": val,
                                "preferences": prefs_val,
                            }))?
                        );
                    } else {
                        println!("Updated {key} = {} (saved to config).", if val { "on" } else { "off" });
                    }
                    Ok(0)
                }
                _ => emit_usage_error(
                    &format!("Invalid prefs action '{sub}'. Expected show|set."),
                    as_json,
                ),
            }
        }
        "invite" => {
            let reveal = take_bool_flag(&mut args, "--reveal");
            let sub = args
                .get(1)
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| "status".to_string());
            if args.len() > 2 {
                return emit_usage_error(
                    "Usage: piulink-host invite <status|enable|rotate|disable> [--reveal] [--json]",
                    as_json,
                );
            }
            let config = make_config();
            match sub.as_str() {
                "status" => {
                    #[cfg(windows)]
                    let pipe_reply = LocalAccessClient::send(
                        &pipe_name,
                        &WireRequest::simple("status"),
                        2000,
                    )
                    .ok();
                    #[cfg(not(windows))]
                    let pipe_reply: Option<piulink_host_core::local_access::WireReply> = None;

                    if let Some(st) = pipe_reply.and_then(|r| r.state) {
                        let shown_link = st.link.as_deref().map(|l| {
                            if reveal {
                                l.to_string()
                            } else {
                                redact_invite_link(l)
                            }
                        });
                        if as_json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "via": "localAccess",
                                    "enabled": st.enabled,
                                    "hasPassword": st.has_password,
                                    "invitationPresentations": st.invitation_presentations,
                                    "linkRedacted": st.link.is_some() && !reveal,
                                    "link": shown_link,
                                }))?
                            );
                        } else if st.enabled {
                            println!(
                                "Invite enabled: true (presentations: {}, link: {})",
                                st.invitation_presentations,
                                shown_link.as_deref().unwrap_or("<none>")
                            );
                        } else {
                            println!("Invite enabled: false");
                        }
                        return Ok(0);
                    }

                    let auth =
                        DeviceAccessAuthority::open(config.root_dir.join("device-access.json"))?;
                    let raw_link = auth.invite_link();
                    let shown_link = raw_link.map(|l| {
                        if reveal {
                            l.to_string()
                        } else {
                            redact_invite_link(l)
                        }
                    });
                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "via": "offline",
                                "enabled": auth.invite_enabled(),
                                "hasPassword": auth.has_password(),
                                "linkRedacted": raw_link.is_some() && !reveal,
                                "link": shown_link,
                            }))?
                        );
                    } else if auth.invite_enabled() {
                        println!(
                            "Invite enabled: true (offline, link: {})",
                            shown_link.as_deref().unwrap_or("<none>")
                        );
                    } else {
                        println!("Invite enabled: false (offline)");
                    }
                    Ok(0)
                }
                "enable" | "rotate" | "disable" => {
                    #[cfg(windows)]
                    {
                        let wire_cmd = match sub.as_str() {
                            "enable" => "enableInvite",
                            "rotate" => "rotateInvite",
                            "disable" => "disableInvite",
                            _ => unreachable!(),
                        };
                        let reply = LocalAccessClient::send(
                            &pipe_name,
                            &WireRequest::simple(wire_cmd),
                            5000,
                        )?;
                        if let Some(err) = reply.error {
                            bail!("{err}");
                        }
                        let Some(st) = reply.state else {
                            bail!("Host returned empty state.");
                        };
                        if as_json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": true,
                                    "action": sub,
                                    "enabled": st.enabled,
                                    "invitationPresentations": st.invitation_presentations,
                                    "link": st.link,
                                }))?
                            );
                        } else if sub == "disable" {
                            println!("Invite disabled.");
                        } else if let Some(link) = &st.link {
                            println!("{link}");
                        } else {
                            println!("Invite enabled: {}", st.enabled);
                        }
                        Ok(0)
                    }
                    #[cfg(not(windows))]
                    {
                        bail!("invite mutations require Windows named pipes.");
                    }
                }
                _ => emit_usage_error(
                    &format!("Invalid invite subcommand '{sub}'. Expected status|enable|rotate|disable."),
                    as_json,
                ),
            }
        }
        "devices" => {
            let sub = args
                .get(1)
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| "list".to_string());
            let config = make_config();
            match sub.as_str() {
                "list" => {
                    if args.len() > 2 {
                        return emit_usage_error(
                            "Usage: piulink-host devices [list|revoke <fp>|remove <fp>] [--json]",
                            as_json,
                        );
                    }
                    #[cfg(windows)]
                    let pipe_reply = LocalAccessClient::send(
                        &pipe_name,
                        &WireRequest::simple("devices"),
                        2500,
                    )
                    .ok();
                    #[cfg(not(windows))]
                    let pipe_reply: Option<piulink_host_core::local_access::WireReply> = None;

                    let (via, devices) = if let Some(devs) =
                        pipe_reply.and_then(|r| r.state).and_then(|s| s.devices)
                    {
                        ("localAccess", devs)
                    } else {
                        let auth = DeviceAccessAuthority::open(
                            config.root_dir.join("device-access.json"),
                        )?;
                        ("offline", auth.devices().to_vec())
                    };

                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "via": via,
                                "count": devices.len(),
                                "devices": devices,
                            }))?
                        );
                    } else if devices.is_empty() {
                        println!("No paired devices ({via}).");
                    } else {
                        for d in &devices {
                            println!("{}  trusted={}  fp={}", d.name, d.trusted, d.fingerprint);
                        }
                    }
                    Ok(0)
                }
                "revoke" | "remove" => {
                    if args.len() != 3 || args[2].trim().is_empty() {
                        return emit_usage_error(
                            &format!("Usage: piulink-host devices {sub} <fingerprint> [--json]"),
                            as_json,
                        );
                    }
                    #[cfg(windows)]
                    {
                        let fp = args[2].trim().to_string();
                        let wire_cmd = if sub == "revoke" {
                            "revokeDeviceTrust"
                        } else {
                            "removeDevice"
                        };
                        let mut req = WireRequest::simple(wire_cmd);
                        req.device_fingerprint = Some(fp.clone());
                        let reply = LocalAccessClient::send(&pipe_name, &req, 5000)?;
                        if let Some(err) = reply.error {
                            bail!("{err}");
                        }
                        let Some(st) = reply.state else {
                            bail!("Host returned empty state.");
                        };
                        if as_json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": true,
                                    "action": sub,
                                    "fingerprint": fp,
                                    "deviceOutcome": st.device_outcome,
                                    "devices": st.devices,
                                }))?
                            );
                        } else {
                            println!("Device {fp} action '{sub}' completed ({:?}).", st.device_outcome);
                        }
                        Ok(0)
                    }
                    #[cfg(not(windows))]
                    {
                        bail!("devices mutations require Windows named pipes.");
                    }
                }
                _ => emit_usage_error(
                    &format!("Invalid devices subcommand '{sub}'. Expected list|revoke|remove."),
                    as_json,
                ),
            }
        }
        "approvals" => {
            let sub = args
                .get(1)
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| "status".to_string());
            let config = make_config();
            match sub.as_str() {
                "status" | "pending" => {
                    if args.len() > 2 {
                        return emit_usage_error(
                            "Usage: piulink-host approvals [status|approve <id>|reject <id>] [--json]",
                            as_json,
                        );
                    }
                    #[cfg(windows)]
                    let pipe_reply = LocalAccessClient::send(
                        &pipe_name,
                        &WireRequest::simple("status"),
                        2500,
                    )
                    .ok();
                    #[cfg(not(windows))]
                    let pipe_reply: Option<piulink_host_core::local_access::WireReply> = None;

                    let (via, pending) = if let Some(st) = pipe_reply.and_then(|r| r.state) {
                        ("localAccess", st.approval)
                    } else {
                        let auth = DeviceAccessAuthority::open(
                            config.root_dir.join("device-access.json"),
                        )?;
                        ("offline", auth.pending_approval())
                    };

                    if as_json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "via": via,
                                "hasPending": pending.is_some(),
                                "pending": pending,
                            }))?
                        );
                    } else if let Some(p) = &pending {
                        println!(
                            "Pending approval ({via}): id={} label=\"{}\"",
                            p.id, p.label
                        );
                    } else {
                        println!("No pending approval requests ({via}).");
                    }
                    Ok(0)
                }
                "approve" | "allow" | "reject" | "deny" => {
                    if args.len() != 3 || args[2].trim().is_empty() {
                        return emit_usage_error(
                            "Usage: piulink-host approvals <approve|reject> <approval_id> [--json]",
                            as_json,
                        );
                    }
                    #[cfg(windows)]
                    {
                        let id = args[2].trim().to_string();
                        let is_approve = matches!(sub.as_str(), "approve" | "allow");
                        let wire_cmd = if is_approve { "approve" } else { "rejectApproval" };
                        let mut req = WireRequest::simple(wire_cmd);
                        req.approval = Some(id.clone());
                        let reply = LocalAccessClient::send(&pipe_name, &req, 5000)?;
                        if let Some(err) = reply.error {
                            bail!("{err}");
                        }
                        let Some(st) = reply.state else {
                            bail!("Host returned empty state.");
                        };
                        let action_label = if is_approve { "approve" } else { "reject" };
                        if as_json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&serde_json::json!({
                                    "ok": true,
                                    "action": action_label,
                                    "id": id,
                                    "pending": st.approval,
                                }))?
                            );
                        } else {
                            println!("Approval {id}: {action_label} succeeded.");
                        }
                        Ok(0)
                    }
                    #[cfg(not(windows))]
                    {
                        bail!("approvals mutations require Windows named pipes.");
                    }
                }
                _ => emit_usage_error(
                    &format!("Invalid approvals subcommand '{sub}'. Expected status|approve|reject."),
                    as_json,
                ),
            }
        }
        "mcp" => {
            if args.len() > 1 {
                return emit_usage_error(
                    &format!("Unexpected argument '{}'. Usage: piulink-host mcp [--pipe-name <name>]", args[1]),
                    as_json,
                );
            }
            let ctx = crate::mcp::McpContext {
                config: make_config(),
                pipe_name,
                explicit_data_dir,
            };
            crate::mcp::run_mcp_stdio(&ctx)
        }
        "terminal-helper" => crate::terminal::run_terminal_helper(&args[1..]),
        "terminal-attach" => crate::terminal::run_terminal_attach(&args[1..]),
        other => {
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::json!({ "error": format!("Invalid command: {other}") })
                    )?
                );
            } else {
                eprintln!("Invalid command: {other}. Run `piulink-host --help`.");
            }
            Ok(64)
        }
    }
}

pub fn run_cli_with_tty(raw_args: &[String], stdin_is_tty: bool) -> u8 {
    let as_json = raw_args.iter().any(|a| a.eq_ignore_ascii_case("--json"));
    match run_inner(raw_args, stdin_is_tty) {
        Ok(code) => code,
        Err(err) => {
            if as_json {
                let _ = serde_json::to_string_pretty(&serde_json::json!({ "error": err.to_string() }))
                    .map(|s| println!("{s}"));
            } else {
                eprintln!("{err}");
            }
            1
        }
    }
}

pub fn run_cli(raw_args: &[String]) -> u8 {
    run_cli_with_tty(raw_args, is_stdin_console_tty())
}

fn classify_host_log_level(line: &str, source: &str) -> &'static str {
    if source == "service-crash.log" || source == "last-launch-error.log" {
        return "error";
    }
    let upper = line.to_ascii_uppercase();
    if upper.contains("ERROR")
        || upper.contains("PANIC")
        || upper.contains("CRASH")
        || upper.contains("EXCEPTION")
        || upper.contains("FATAL")
        || upper.contains("FAILED")
        || upper.contains(" FAIL ")
        || line.contains("Error:")
    {
        "error"
    } else if upper.contains("WARN") || line.contains("Reopening desktop capture") {
        "warn"
    } else {
        "info"
    }
}

fn push_unique_log_candidate(
    list: &mut Vec<(String, PathBuf)>,
    label: &str,
    path: PathBuf,
) {
    if path.is_file() && !list.iter().any(|(_, existing)| existing == &path) {
        list.push((label.to_string(), path));
    }
}

fn collect_host_log_sources(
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
        if let Some(p) = locate_stream_log_path(config, explicit_data_dir) {
            push_unique_log_candidate(&mut out, "stream-host.log", p);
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
            if c.is_file() {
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
            if c.is_file() {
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

fn read_tail_lines(path: &std::path::Path, max_lines: usize) -> Result<Vec<String>> {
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
    let mut newline_count = 0usize;

    while pos > 0 && scanned < MAX_SCAN_BYTES {
        let to_read = pos.min(CHUNK_SIZE).min(MAX_SCAN_BYTES - scanned);
        pos -= to_read;
        scanned += to_read;
        file.seek(SeekFrom::Start(pos))?;
        let mut buf = vec![0u8; to_read as usize];
        file.read_exact(&mut buf)?;
        newline_count += buf.iter().filter(|&&b| b == b'\n').count();
        chunks.push(buf);
        if newline_count > max_lines {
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
    let start = lines.len().saturating_sub(max_lines);
    Ok(lines[start..].iter().map(|s| (*s).to_string()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_tail_lines_returns_exact_tail_without_loading_whole_file() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-cli-tail-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.log");
        let mut content = String::new();
        for i in 1..=5000 {
            content.push_str(&format!("line-{i:04}: payload padding abcdefghijklmnopqrstuvwxyz\n"));
        }
        std::fs::write(&path, content.as_bytes()).unwrap();
        let tail = read_tail_lines(&path, 5).unwrap();
        assert_eq!(tail.len(), 5);
        assert!(tail[0].starts_with("line-4996:"));
        assert!(tail[4].starts_with("line-5000:"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn logs_rejects_invalid_lines_flag_instead_of_defaulting() {
        let code = run_cli(&[
            "logs".to_string(),
            "--lines".to_string(),
            "not_a_number".to_string(),
        ]);
        assert_eq!(code, 64);
    }

    #[test]
    fn displays_and_stream_log_reject_invalid_lines_flag() {
        assert_eq!(
            run_cli(&[
                "displays".to_string(),
                "--lines".to_string(),
                "0".to_string(),
            ]),
            64
        );
        assert_eq!(
            run_cli(&[
                "stream-log".to_string(),
                "--lines".to_string(),
                "abc".to_string(),
            ]),
            64
        );
    }

    #[test]
    fn summarize_stream_log_lines_extracts_latest_markers_and_diagnostics() {
        let lines: Vec<String> = vec![
            "[2026-12-24 10:00:01] INFO Video encoder selected: nvenc (h265)",
            "[2026-12-24 10:00:01] INFO Video capture route: dxgi-duplication on \\\\.\\DISPLAY1",
            "[2026-12-24 10:00:02] WARN Reopening desktop capture after DXGI_ERROR_ACCESS_LOST",
            "[2026-12-24 10:00:02] INFO Video capture route: dxgi-duplication on \\\\.\\DISPLAY2",
            "[2026-12-24 10:00:03] INFO Video capture mode updated: 1920x1080@60",
            "[2026-12-24 10:00:04] INFO Sent desktop frame 1: 1920x1080",
            "[2026-12-24 10:00:05] INFO Live encoder bitrate ACK 25000 kbps",
            "[2026-12-24 10:00:06] ERROR Failed to acquire next frame",
            "[2026-12-24 10:00:07] WARN High encode latency 28ms",
            "[2026-12-24 10:00:08] Video encoder selected: amf (hevc)",
            "[2026-12-24 10:00:09] Error: encoder reset needed",
            "[2026-12-24 10:00:10] Live encoder bitrate ACK 30000 kbps",
            "[2026-12-24 10:00:11] FAIL pipeline stalled",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        let s = summarize_stream_log_lines(&lines);
        assert_eq!(
            s.last_encoder.as_deref(),
            Some("[2026-12-24 10:00:08] Video encoder selected: amf (hevc)")
        );
        assert_eq!(
            s.last_capture_route.as_deref(),
            Some("[2026-12-24 10:00:02] INFO Video capture route: dxgi-duplication on \\\\.\\DISPLAY2")
        );
        assert_eq!(
            s.last_mode_update.as_deref(),
            Some("[2026-12-24 10:00:04] INFO Sent desktop frame 1: 1920x1080")
        );
        assert_eq!(
            s.last_bitrate_ack.as_deref(),
            Some("[2026-12-24 10:00:10] Live encoder bitrate ACK 30000 kbps")
        );
        assert_eq!(s.errors.len(), 4);
        assert_eq!(s.warnings.len(), 2);
    }

    #[test]
    fn new_stateless_commands_succeed_when_files_and_pipe_are_missing() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-cli-empty-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let data_dir_str = dir.display().to_string();
        let missing_pipe = format!("ATIPiuLabs.PiuLink.Missing.{}", uuid::Uuid::new_v4().simple());

        assert_eq!(
            run_cli(&[
                "displays".to_string(),
                "--data-dir".to_string(),
                data_dir_str.clone(),
                "--json".to_string(),
            ]),
            0
        );
        assert_eq!(
            run_cli(&[
                "stream-log".to_string(),
                "--data-dir".to_string(),
                data_dir_str.clone(),
                "--json".to_string(),
            ]),
            0
        );
        assert_eq!(
            run_cli(&[
                "summary".to_string(),
                "--data-dir".to_string(),
                data_dir_str,
                "--pipe-name".to_string(),
                missing_pipe,
                "--json".to_string(),
            ]),
            0
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn locate_stream_log_path_finds_log_under_explicit_data_dir() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-cli-streamlog-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let logs_dir = dir.join("logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        let cfg = HostConfig::new(dir.clone());
        assert!(locate_stream_log_path(&cfg, true).is_none());

        let log_path = logs_dir.join("stream-host.log");
        std::fs::write(
            &log_path,
            "Video encoder selected: nvenc\nLive encoder bitrate ACK 20000\n",
        )
        .unwrap();
        assert_eq!(locate_stream_log_path(&cfg, true).as_deref(), Some(log_path.as_path()));

        let code = run_cli(&[
            "stream-log".to_string(),
            "--data-dir".to_string(),
            dir.display().to_string(),
            "--lines".to_string(),
            "10".to_string(),
            "--json".to_string(),
        ]);
        assert_eq!(code, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_driver_install_warnings_reads_persisted_msi_custom_action_errors() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-cli-drvwarn-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = HostConfig::new(dir.clone());
        std::fs::write(
            dir.join("virtual-devices-state.json"),
            r#"{"displayPhase":"failed","displayError":"--msi-install-display: pnputil failed (exit Some(5))","lastError":"--msi-install-display: pnputil failed (exit Some(5))"}"#,
        )
        .unwrap();
        let warnings = load_driver_install_warnings(&cfg, true);
        assert_eq!(
            warnings,
            vec!["--msi-install-display: pnputil failed (exit Some(5))".to_string()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn logs_source_and_level_filters_cover_prelogin_crash_and_stream_logs() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-cli-logsources-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::write(
            dir.join("logs").join("prelogin-host.log"),
            "INFO prelogin desk ready\nWARN session switched\nERROR desktop token failed\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("service-crash.log"),
            "thread 'main' panicked at capture loop\n",
        )
        .unwrap();

        let cfg = HostConfig::new(dir.clone());
        let all_sources = collect_host_log_sources(&cfg, true, "all");
        let labels: Vec<&str> = all_sources.iter().map(|(l, _)| l.as_str()).collect();
        assert!(labels.contains(&"prelogin-host.log"));
        assert!(labels.contains(&"service-crash.log"));
        assert_eq!(classify_host_log_level("anything", "service-crash.log"), "error");
        assert_eq!(classify_host_log_level("WARN session switched", "prelogin-host.log"), "warn");
        assert_eq!(classify_host_log_level("INFO prelogin desk ready", "prelogin-host.log"), "info");

        assert_eq!(
            run_cli(&[
                "logs".to_string(),
                "--data-dir".to_string(),
                dir.display().to_string(),
                "--source".to_string(),
                "prelogin".to_string(),
                "--level".to_string(),
                "warn".to_string(),
                "--json".to_string(),
            ]),
            0
        );
        assert_eq!(
            run_cli(&[
                "logs".to_string(),
                "--source".to_string(),
                "unknown".to_string(),
            ]),
            64
        );
        assert_eq!(
            run_cli(&["version".to_string(), "--json".to_string()]),
            0
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn make_healthy_snapshot() -> HostSnapshot {
        use piulink_host_core::models::{ComponentHealth, GpuInfo};
        HostSnapshot {
            checked_at: "2026-12-25T00:00:00Z".to_string(),
            device_name: "TestHost".to_string(),
            windows_version: "windows (x86_64)".to_string(),
            architecture: "x86_64".to_string(),
            gpus: vec![GpuInfo::classify("NVIDIA GeForce RTX 5090")],
            tailscale: ComponentHealth::new("Tailscale", ComponentState::Stopped, "off", None),
            sunshine: ComponentHealth::new(
                "Streaming Engine",
                ComponentState::Ready,
                "Service PiuLinkStreamHost running and verified PiuLink engine on port 48989",
                None,
            ),
            tailscale_ip: None,
            sunshine_endpoint: Some(ComponentHealth::new(
                "HTTP Discovery",
                ComponentState::Ready,
                "TCP 48989 verified (PiuLink /serverinfo OK)",
                None,
            )),
            firewall: Some(
                ComponentHealth::new(
                    "Windows Firewall",
                    ComponentState::Ready,
                    "2 enabled PiuLink inbound rule(s)",
                    None,
                )
                .with_code("FIREWALL_OK"),
            ),
            display: Some(ComponentHealth::new(
                "Display",
                ComponentState::Ready,
                "Physical display available",
                None,
            )),
            lan_addresses: vec!["192.168.1.50".to_string()],
        }
    }

    #[test]
    fn health_findings_and_strict_exit_codes_cover_all_deep_failure_modes() {
        use piulink_host_core::models::ComponentHealth;

        let ports = DerivedPorts::from_http(DEFAULT_HTTP_PORT);
        let healthy = make_healthy_snapshot();
        let (status, findings) =
            evaluate_health_findings(&healthy, &ports, &[], None, Some(true));
        assert_eq!(status, "healthy");
        assert!(findings.is_empty());
        assert_eq!(strict_health_exit_code(status, true), 0);
        assert_eq!(strict_health_exit_code(status, false), 0);

        // 1. Third-party firewall (Huorong / 360) + driver install warning -> degraded (exit 4)
        let mut degraded = make_healthy_snapshot();
        degraded.firewall = Some(
            ComponentHealth::new(
                "Windows Firewall",
                ComponentState::NeedsAttention,
                "Third-party security/firewall active: 火绒安全",
                Some("Detected 火绒安全. Ensure inbound TCP 48011/48989 and UDP 48998-49000 are allowed.".to_string()),
            )
            .with_code("FIREWALL_THIRD_PARTY_CONTROLLED"),
        );
        let drv_warnings = vec!["--msi-install-display: pnputil failed (exit 5)".to_string()];
        let (status_deg, findings_deg) =
            evaluate_health_findings(&degraded, &ports, &drv_warnings, None, Some(true));
        assert_eq!(status_deg, "degraded");
        assert_eq!(strict_health_exit_code(status_deg, true), 4);
        assert_eq!(strict_health_exit_code(status_deg, false), 0);
        assert!(findings_deg.iter().any(|f| {
            f.code == "FIREWALL_THIRD_PARTY_CONTROLLED"
                && f.severity == "warning"
                && f.summary.contains("piulink-stream-host.exe")
                && f.summary.contains("48011")
        }));
        assert!(findings_deg.iter().any(|f| {
            f.code == "DRIVER_INSTALL_WARNING"
                && f.suggested_command == "piulink-host vdev status --json"
        }));

        // 2. Service stopped + endpoint unreachable + display not ready -> unhealthy (exit 3)
        let mut unhealthy = make_healthy_snapshot();
        unhealthy.sunshine = ComponentHealth::new(
            "Streaming Engine",
            ComponentState::Stopped,
            "Windows service PiuLinkStreamHost is Stopped (port 48989 not ready)",
            None,
        );
        unhealthy.sunshine_endpoint = Some(ComponentHealth::new(
            "HTTP Discovery",
            ComponentState::Stopped,
            "TCP 48989 unreachable",
            None,
        ));
        unhealthy.display = Some(
            ComponentHealth::new(
                "Display",
                ComponentState::NeedsAttention,
                "No physical display and no PiuLink virtual display installed",
                None,
            )
            .with_code("DISPLAY_NOT_READY"),
        );
        let (status_unh, findings_unh) =
            evaluate_health_findings(&unhealthy, &ports, &[], Some(&[]), Some(true));
        assert_eq!(status_unh, "unhealthy");
        assert_eq!(strict_health_exit_code(status_unh, true), 3);
        assert_eq!(strict_health_exit_code(status_unh, false), 0);
        assert!(findings_unh.iter().any(|f| {
            f.code == "SERVICE_STOPPED"
                && f.suggested_command == "piulink-host service start --json"
        }));
        assert!(findings_unh
            .iter()
            .any(|f| f.code == "ENDPOINT_UNREACHABLE"));
        assert!(findings_unh.iter().any(|f| {
            f.code == "DISPLAY_NOT_READY"
                && f.suggested_command == "piulink-host vdev install-vdd --json"
        }));

        // 3. Running service with worker port not listening + headless VDD installed but disabled
        let mut port_down = make_healthy_snapshot();
        port_down.sunshine = ComponentHealth::new(
            "Streaming Engine",
            ComponentState::Stopped,
            "Windows service PiuLinkStreamHost is Running, but piulink-stream-host.exe is not running (port 48989 not listening)",
            None,
        );
        port_down.display = Some(ComponentHealth::new(
            "Display",
            ComponentState::Ready,
            "PiuLink virtual display installed",
            None,
        ));
        let (status_pd, findings_pd) =
            evaluate_health_findings(&port_down, &ports, &[], Some(&[]), Some(true));
        assert_eq!(status_pd, "unhealthy");
        assert!(findings_pd.iter().any(|f| {
            f.code == "PORT_NOT_LISTENING"
                && f.suggested_command == "piulink-host service restart --json"
        }));
        assert!(findings_pd.iter().any(|f| {
            f.code == "DISPLAY_NOT_READY"
                && f.suggested_command == "piulink-host vdev create-vdd --json"
        }));
    }

    #[test]
    fn upload_logs_dry_run_is_offline_and_non_tty_without_yes_returns_exit_2() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-cli-upload-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::write(
            dir.join("logs").join("host.log"),
            r#"WARN config=C:\Users\SecretUser\AppData\Local\host.conf peer=192.168.50.99 token=superSecretToken99"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("service-crash.log"),
            "PANIC encoder crash at C:\\Users\\SecretUser\\crash.dmp\n",
        )
        .unwrap();
        let data_dir_str = dir.display().to_string();

        // 1. --dry-run succeeds locally with exit code 0
        let dry_code = run_cli_with_tty(
            &[
                "upload-logs".to_string(),
                "--data-dir".to_string(),
                data_dir_str.clone(),
                "--dry-run".to_string(),
                "--correlate".to_string(),
                "abcdef0123456789abcd".to_string(),
                "--description".to_string(),
                "Black screen on C:\\Users\\SecretUser\\Desktop from 10.0.0.8".to_string(),
                "--json".to_string(),
            ],
            false,
        );
        assert_eq!(dry_code, 0);

        // Verify exact payload structure & scrubbing
        let cfg = HostConfig::new(dir.clone());
        let snap = make_healthy_snapshot();
        let log_events = collect_host_log_tail_events_for_config(&cfg, true, 1_750_000_000);
        let payload = build_host_diagnostics_upload_payload(
            1_750_000_000,
            "windows-host",
            env!("CARGO_PKG_VERSION"),
            Some("abcdef0123456789abcd"),
            Some("Black screen on C:\\Users\\SecretUser\\Desktop from 10.0.0.8"),
            &snap,
            log_events,
        );
        let raw_json = serde_json::to_string(&payload).unwrap();
        assert_eq!(payload["schema"], 1);
        assert_eq!(payload["platform"], "windows-host");
        assert!(payload["description"].as_str().unwrap().chars().count() <= 500);
        assert!(!raw_json.contains("SecretUser"), "leaked username: {raw_json}");
        assert!(!raw_json.contains("192.168.50.99"), "leaked IP: {raw_json}");
        assert!(!raw_json.contains("10.0.0.8"), "leaked desc IP: {raw_json}");
        assert!(!raw_json.contains("superSecretToken99"), "leaked secret: {raw_json}");
        for ev in payload["events"].as_array().unwrap() {
            let code = ev["code"].as_str().unwrap();
            assert!(
                matches!(code, "diag.snapshot" | "host.health" | "host.crash" | "host.log"),
                "unexpected event code: {code}"
            );
        }

        // 2. Non-TTY without --dry-run and without --yes MUST return exit code 2
        let confirm_code = run_cli_with_tty(
            &[
                "upload-logs".to_string(),
                "--data-dir".to_string(),
                data_dir_str,
                "--json".to_string(),
            ],
            false,
        );
        assert_eq!(confirm_code, 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prefs_lease_invite_devices_and_approvals_offline_and_validation() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-cli-mgmt-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let data_str = dir.display().to_string();
        let missing_pipe = format!("ATIPiuLabs.PiuLink.Missing.{}", uuid::Uuid::new_v4().simple());

        // 1. prefs show + set all 8 non-password prefs offline
        assert_eq!(
            run_cli(&[
                "prefs".to_string(),
                "show".to_string(),
                "--data-dir".to_string(),
                data_str.clone(),
                "--pipe-name".to_string(),
                missing_pipe.clone(),
                "--json".to_string(),
            ]),
            0
        );
        for key in [
            "autoStart",
            "silentStart",
            "recoverWindows",
            "sessionGuardian",
            "autoUnlockEnabled",
            "exclusiveDisplay",
            "smartDisplay",
            "staticLowHz",
        ] {
            assert_eq!(
                run_cli(&[
                    "prefs".to_string(),
                    "set".to_string(),
                    key.to_string(),
                    "on".to_string(),
                    "--data-dir".to_string(),
                    data_str.clone(),
                    "--pipe-name".to_string(),
                    missing_pipe.clone(),
                    "--json".to_string(),
                ]),
                0
            );
        }
        // Enabling `public` without a host password must fail closed (exit 1)
        assert_eq!(
            run_cli(&[
                "prefs".to_string(),
                "set".to_string(),
                "public".to_string(),
                "on".to_string(),
                "--data-dir".to_string(),
                data_str.clone(),
                "--pipe-name".to_string(),
                missing_pipe.clone(),
                "--json".to_string(),
            ]),
            1
        );

        // 2. lease status + reset clears leftover display_device.state
        let persistence_file = dir.join("display_device.state");
        std::fs::write(&persistence_file, b"{}").unwrap();
        assert_eq!(
            run_cli(&[
                "lease".to_string(),
                "status".to_string(),
                "--data-dir".to_string(),
                data_str.clone(),
                "--pipe-name".to_string(),
                missing_pipe.clone(),
                "--json".to_string(),
            ]),
            0
        );
        assert_eq!(
            run_cli(&[
                "lease".to_string(),
                "reset".to_string(),
                "--data-dir".to_string(),
                data_str.clone(),
                "--pipe-name".to_string(),
                missing_pipe.clone(),
                "--json".to_string(),
            ]),
            0
        );
        assert!(!persistence_file.exists());

        // 3. invite status redacts secret fragment by default, devices list & approvals status work offline
        assert_eq!(
            redact_invite_link("https://47.93.41.226:8443/piulink/join#secret.fragment"),
            "https://47.93.41.226:8443/piulink/join#<redacted>"
        );
        for sub in ["invite", "devices", "approvals"] {
            assert_eq!(
                run_cli(&[
                    sub.to_string(),
                    "--data-dir".to_string(),
                    data_str.clone(),
                    "--pipe-name".to_string(),
                    missing_pipe.clone(),
                    "--json".to_string(),
                ]),
                0
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
