use super::{displays::read_recovery_log_tail, emit_usage_error, Result};
use anyhow::bail;
use piulink_host_core::config::HostConfig;
use piulink_host_core::local_access::{LocalAccessClient, WireRequest};
use piulink_host_core::recovery::DisplayRecoveryJournal;
use std::time::Duration;

pub(super) fn cmd_end_stream(as_json: bool, pipe_name: &str) -> Result<u8> {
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
            cli_println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "ok": true,
                    "message": msg,
                }))?
            );
        } else if msg.to_ascii_lowercase().contains("closed") {
            cli_println!("{msg}");
        } else {
            cli_println!("Streaming application closed ({msg})");
        }
        Ok(0)
    }
    #[cfg(not(windows))]
    {
        bail!("end-stream requires Windows named pipes.");
    }
}

pub(super) fn cmd_repair_desktop(as_json: bool, pipe_name: &str, config: &HostConfig) -> Result<u8> {
    #[cfg(windows)]
    {
        let mut req = WireRequest::simple("hostAction");
        req.action_name = Some("repairDesktop".to_string());
        if let Ok(reply) = LocalAccessClient::send(&pipe_name, &req, 1500) {
            if let Some(err) = reply.error {
                if as_json {
                    cli_println!(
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
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "ok": true,
                        "via": "localAccess",
                        "message": msg,
                    }))?
                );
            } else {
                cli_println!("{msg}");
            }
            return Ok(0);
        }
    }
        let report = DisplayRecoveryJournal::new(config.root_dir.join("display-recovery.json"))
        .repair_desktop()?;
    if as_json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": report.succeeded,
                "via": "journal",
                "message": report.message,
            }))?
        );
    } else {
        cli_println!("{}", report.message);
    }
    if !report.succeeded {
        return Ok(1);
    }
    Ok(0)
}

pub(super) fn cmd_recover_windows(as_json: bool, pipe_name: &str, config: &HostConfig) -> Result<u8> {
    #[cfg(windows)]
    {
        let mut req = WireRequest::simple("hostAction");
        req.action_name = Some("recoverWindows".to_string());
        if let Ok(reply) = LocalAccessClient::send(&pipe_name, &req, 2500) {
            if let Some(err) = reply.error {
                if as_json {
                    cli_println!(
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
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "ok": true,
                        "via": "localAccess",
                        "message": msg,
                    }))?
                );
            } else {
                cli_println!("{msg}");
            }
            return Ok(0);
        }
    }
        let report = DisplayRecoveryJournal::new(config.root_dir.join("display-recovery.json"))
        .repair_desktop()?;
    if !report.succeeded {
        if as_json {
            cli_println!(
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
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "ok": true,
                "via": "offline",
                "movedWindows": moved,
                "message": msg,
            }))?
        );
    } else {
        cli_println!("{msg}");
    }
    Ok(0)
}

pub(super) fn cmd_service(args: &[String], as_json: bool, pipe_name: &str, config: &HostConfig) -> Result<u8> {
    let action = args.get(1).map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "status".to_string());
    if args.len() > 2 {
        bail!("Usage: piulink-host service [status|start|stop|restart|refresh] [--json]");
    }
    let svc_name = piulink_host_core::service_control::RUST_STREAM_SERVICE_NAME;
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
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "service": scm,
                        "localAccessRunning": pipe_state.is_some(),
                        "hostReady": pipe_state.as_ref().map(|s| s.ready),
                        "activeStreams": pipe_state.as_ref().map(|s| s.active_stream_count),
                    }))?
                );
            } else {
                cli_println!(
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
                        cli_println!(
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
                        cli_println!("{msg}");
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
                    cli_println!(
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
                    cli_println!("{msg}");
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
                cli_println!(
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

pub(super) fn cmd_lease(args: &[String], as_json: bool, pipe_name: &str, config: &HostConfig) -> Result<u8> {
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
            let (recovery_log_path, recovery_log) = read_recovery_log_tail(config, 15);
            if as_json {
                cli_println!(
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
                cli_println!(
                    "Pending display recovery journal: {} ({})",
                    pending.is_some(),
                    journal_path.display()
                );
                cli_println!(
                    "Persisted display device lease state: {} ({})",
                    persistence_exists,
                    persistence_path.display()
                );
                if let Some(st) = &stream_state {
                    cli_println!(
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
                cli_println!(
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
                cli_println!(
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
