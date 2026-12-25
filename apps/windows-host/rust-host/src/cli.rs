//! CLI subcommand implementation embedded in `PiuLink.Host.exe` (invoked via `--cli`
//! from the thin `piulink-host.exe` console shim).

use anyhow::{bail, Result};
use piulink_host_core::companion::{enumerate_displays, CompanionBounds, CompanionDisplay};
use piulink_host_core::config::{HostConfig, DEFAULT_HTTP_PORT, MAX_PORT, MIN_PORT};
use piulink_host_core::diagnostics::{parse_probe_target, HostDiagnosticsService};
use piulink_host_core::local_access::{LocalAccessClient, WireRequest, DEFAULT_PIPE_NAME};
use piulink_host_core::recovery::DisplayRecoveryJournal;
use piulink_host_core::shared_text::local_data_dir;
use serde::Serialize;
use std::path::PathBuf;
use std::time::Duration;

const HELP: &str = "\
PiuLink Host CLI for Windows (Pure Rust)

  piulink-host doctor [--json]
  piulink-host check [--json] [--pipe-name <name>]
  piulink-host status [--json] [--pipe-name <name>]
  piulink-host summary [--json] [--pipe-name <name>]
  piulink-host displays [--lines <n>] [--json]
  piulink-host stream-log [--lines <n>] [--json]
  piulink-host port
  piulink-host set-port <1024-65514|default>
  piulink-host end-stream [--json] [--pipe-name <name>]
  piulink-host repair-desktop [--json] [--pipe-name <name>]
  piulink-host recover-windows [--json] [--pipe-name <name>]
  piulink-host vdev [status|create-vdd|disable-vdd|install-vdd|install-mic] [--json] [--pipe-name <name>]
  piulink-host service [status|start|stop|restart|refresh] [--json] [--pipe-name <name>]
  piulink-host probe <host[:port]> [--json]
  piulink-host logs [--source <all|stream|host|prelogin|crash|recovery>] [--level <all|warn|error>] [--lines <n>] [--json]
  piulink-host version [--json]
  piulink-host terminal-helper --pipe <name> --token <hex> [--shell <name>] [--cols N] [--rows M]
  piulink-host terminal-attach <id> --pipe <name> --token <hex>
";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DisplaySummary {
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
struct StreamLogSummary {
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

fn run_inner(raw_args: &[String]) -> Result<u8> {
    let mut args: Vec<String> = raw_args.to_vec();
    let as_json = take_bool_flag(&mut args, "--json");
    let pipe_name = extract_flag_value(&mut args, "--pipe-name")?
        .unwrap_or_else(|| DEFAULT_PIPE_NAME.to_string());
    let data_dir = extract_flag_value(&mut args, "--data-dir")?.map(std::path::PathBuf::from);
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
            let snapshot = HostDiagnosticsService::new(make_config()).check();
            if as_json {
                println!("{}", serde_json::to_string_pretty(&snapshot)?);
            } else {
                print!("{}", HostDiagnosticsService::format_report(&snapshot));
            }
            Ok(0)
        }
        "check" => {
            let config = make_config();
            let snapshot = HostDiagnosticsService::new(config.clone()).check();
            let ports = config.derived_ports();
            #[cfg(windows)]
            let pipe_status = LocalAccessClient::send(
                &pipe_name,
                &WireRequest::simple("status"),
                1500,
            )
            .ok();
            #[cfg(not(windows))]
            let pipe_status: Option<piulink_host_core::local_access::WireReply> = None;

            if as_json {
                let payload = serde_json::json!({
                    "snapshot": snapshot,
                    "ports": ports,
                    "localAccessRunning": pipe_status.as_ref().and_then(|r| r.state.as_ref()).is_some(),
                });
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                print!("{}", HostDiagnosticsService::format_report(&snapshot));
                print_port_table(&config);
                println!(
                    "LocalAccess pipe ({pipe_name}): {}",
                    if pipe_status.and_then(|r| r.state).is_some() {
                        "Running"
                    } else {
                        "Not running"
                    }
                );
            }
            Ok(0)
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
                } else {
                    println!("{msg}");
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
            let config = make_config();
            let snapshot = HostDiagnosticsService::new(config.clone()).check();
            let ports = config.derived_ports();
            #[cfg(windows)]
            let pipe_status = LocalAccessClient::send(
                &pipe_name,
                &WireRequest::simple("status"),
                1500,
            )
            .ok();
            #[cfg(not(windows))]
            let pipe_status: Option<piulink_host_core::local_access::WireReply> = None;
            let state = pipe_status.and_then(|r| r.state);
            let local_access_running = state.is_some();

            let displays = collect_displays();
            let (recovery_log_path, recovery_log) = read_recovery_log_tail(&config, 15);
            let driver_warnings = load_driver_install_warnings(&config, data_dir.is_some());
            let stream_log_path = locate_stream_log_path(&config, data_dir.is_some());
            let stream_lines = stream_log_path
                .as_deref()
                .and_then(|p| read_tail_lines(p, 80).ok())
                .unwrap_or_default();
            let stream_summary = summarize_stream_log_lines(&stream_lines);

            if as_json {
                let payload = serde_json::json!({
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
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                print!("{}", HostDiagnosticsService::format_report(&snapshot));
                if !driver_warnings.is_empty() {
                    println!("Driver setup warnings ({}):", driver_warnings.len());
                    for warn in &driver_warnings {
                        println!("  [WARN] {warn}");
                    }
                }
                print_port_table(&config);
                println!(
                    "LocalAccess pipe ({pipe_name}): {}",
                    if local_access_running {
                        "Running"
                    } else {
                        "Not running"
                    }
                );
                if let Some(st) = &state {
                    println!(
                        "  Host ready: {} | Invite enabled: {} | Active streams: {} | Companion: {}",
                        st.ready, st.enabled, st.active_stream_count, st.companion_listening
                    );
                }
                print_displays(&displays);
                if !recovery_log.is_empty() {
                    println!(
                        "Display recovery log (last {} lines):",
                        recovery_log.len()
                    );
                    for line in &recovery_log {
                        println!("  {line}");
                    }
                }
                print_stream_log_summary(
                    stream_log_path.as_ref(),
                    stream_lines.len(),
                    &stream_summary,
                );
            }
            Ok(0)
        }
        "logs" => {
            let source_filter = extract_flag_value(&mut args, "--source")?
                .unwrap_or_else(|| "all".to_string())
                .to_ascii_lowercase();
            if !matches!(
                source_filter.as_str(),
                "all" | "stream" | "host" | "prelogin" | "crash" | "recovery"
            ) {
                let err = format!(
                    "Invalid --source '{source_filter}': expected all|stream|host|prelogin|crash|recovery."
                );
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
            let level_filter = extract_flag_value(&mut args, "--level")?
                .unwrap_or_else(|| "all".to_string())
                .to_ascii_lowercase();
            if !matches!(level_filter.as_str(), "all" | "warn" | "warning" | "error") {
                let err = format!(
                    "Invalid --level '{level_filter}': expected all|warn|error."
                );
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
            let Some(max_lines) = parse_lines_arg(&mut args, 50, 500, as_json)? else {
                return Ok(64);
            };
            if args.len() > 1 {
                let err = format!("Unexpected argument '{}'. Run `piulink-host --help`.", args[1]);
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
            let config = make_config();
            let sources = collect_host_log_sources(&config, data_dir.is_some(), &source_filter);
            let mut entries: Vec<serde_json::Value> = Vec::new();
            for (source_label, path) in sources {
                if let Ok(tail_lines) = read_tail_lines(&path, max_lines) {
                    for line in tail_lines {
                        let lvl = classify_host_log_level(&line, &source_label);
                        let keep = match level_filter.as_str() {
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

pub fn run_cli(raw_args: &[String]) -> u8 {
    let as_json = raw_args.iter().any(|a| a.eq_ignore_ascii_case("--json"));
    match run_inner(raw_args) {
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
}
