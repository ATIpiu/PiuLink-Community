//! CLI subcommand implementation embedded in `PiuLink.Host.exe` (invoked via `--cli`
//! from the thin `piulink-host.exe` console shim).

use anyhow::{bail, Result};
use piulink_host_core::config::{HostConfig, DEFAULT_HTTP_PORT, MAX_PORT, MIN_PORT};
use piulink_host_core::diagnostics::{parse_probe_target, HostDiagnosticsService};
use piulink_host_core::local_access::{LocalAccessClient, WireRequest, DEFAULT_PIPE_NAME};
use piulink_host_core::recovery::DisplayRecoveryJournal;
use std::time::Duration;

const HELP: &str = "\
PiuLink Host CLI for Windows (Pure Rust)

  piulink-host doctor [--json]
  piulink-host check [--json] [--pipe-name <name>]
  piulink-host status [--json] [--pipe-name <name>]
  piulink-host port
  piulink-host set-port <1024-65514|default>
  piulink-host end-stream [--pipe-name <name>]
  piulink-host repair-desktop [--pipe-name <name>]
  piulink-host probe <host[:port]> [--json]
  piulink-host logs [--lines <n>] [--json]
  piulink-host terminal-helper --pipe <name> --token <hex> [--shell <name>] [--cols N] [--rows M]
  piulink-host terminal-attach <id> --pipe <name> --token <hex>
";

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
                println!("Streaming application closed.");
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
                        eprintln!("{err}");
                        return Ok(1);
                    }
                    let msg = reply
                        .action_message
                        .unwrap_or_else(|| "Desktop recovery complete (via running Host).".to_string());
                    println!("{msg}");
                    return Ok(0);
                }
            }
            let config = make_config();
            let report = DisplayRecoveryJournal::new(config.root_dir.join("display-recovery.json"))
                .repair_desktop()?;
            println!("{}", report.message);
            if !report.succeeded {
                return Ok(1);
            }
            Ok(0)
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
        "logs" => {
            let max_lines: usize = extract_flag_value(&mut args, "--lines")?
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(50)
                .clamp(1, 500);
            let config = make_config();
            let mut entries: Vec<serde_json::Value> = Vec::new();
            for (source, name) in [
                ("display-recovery.log", "display-recovery.log"),
                ("last-launch-error.log", "last-launch-error.log"),
            ] {
                let path = config.root_dir.join(name);
                if let Ok(content) = std::fs::read_to_string(&path) {
                    let lines: Vec<&str> = content.lines().collect();
                    let start = lines.len().saturating_sub(max_lines);
                    for line in &lines[start..] {
                        entries.push(serde_json::json!({
                            "source": source,
                            "line": line,
                        }));
                    }
                }
            }
            if as_json {
                println!("{}", serde_json::to_string_pretty(&entries)?);
            } else if entries.is_empty() {
                println!("No Host log entries found in {}.", config.root_dir.display());
            } else {
                for item in &entries {
                    let src = item.get("source").and_then(|v| v.as_str()).unwrap_or("log");
                    let line = item.get("line").and_then(|v| v.as_str()).unwrap_or("");
                    println!("[{src}] {line}");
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
