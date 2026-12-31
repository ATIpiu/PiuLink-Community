use super::{logs::read_tail_lines, parse_lines_arg, Result};
use anyhow::bail;
use piulink_host_core::companion::{enumerate_displays, CompanionBounds, CompanionDisplay};
use piulink_host_core::config::HostConfig;
use piulink_host_core::local_access::{LocalAccessClient, WireRequest};
use piulink_host_core::recovery::DisplayRecoveryJournal;
use std::path::PathBuf;
use std::time::Duration;
use serde::Serialize;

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

pub(super) fn collect_displays() -> Vec<DisplaySummary> {
    enumerate_displays()
        .into_iter()
        .map(DisplaySummary::from)
        .collect()
}

pub(super) fn read_recovery_log_tail(config: &HostConfig, max_lines: usize) -> (PathBuf, Vec<String>) {
    let path = config.root_dir.join("display-recovery.log");
    let lines = read_tail_lines(&path, max_lines).unwrap_or_default();
    (path, lines)
}

pub(super) fn load_driver_install_warnings(config: &HostConfig, explicit_data_dir: bool) -> Vec<String> {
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

pub(super) fn print_displays(displays: &[DisplaySummary]) {
    if displays.is_empty() {
        cli_println!("Active displays: (none)");
        return;
    }
    cli_println!("Active displays ({}):", displays.len());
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
        cli_println!(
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

pub(crate) fn build_displays_json(config: &HostConfig, max_lines: usize) -> serde_json::Value {
    let displays = collect_displays();
    let (recovery_log_path, recovery_log) = read_recovery_log_tail(config, max_lines);
    serde_json::json!({
        "displays": displays,
        "recoveryLogPath": recovery_log_path.display().to_string(),
        "recoveryLog": recovery_log,
    })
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

pub(super) fn cmd_displays(args: &mut Vec<String>, as_json: bool, config: &HostConfig) -> Result<u8> {
    let Some(max_lines) = parse_lines_arg(args, 20, 200, as_json)? else {
        return Ok(64);
    };
        let displays = collect_displays();
    let (recovery_log_path, recovery_log) = read_recovery_log_tail(&config, max_lines);
    if as_json {
        let payload = serde_json::json!({
            "displays": displays,
            "recoveryLogPath": recovery_log_path.display().to_string(),
            "recoveryLog": recovery_log,
        });
        cli_println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        print_displays(&displays);
        if recovery_log.is_empty() {
            cli_println!(
                "Display recovery log ({}): (no entries)",
                recovery_log_path.display()
            );
        } else {
            cli_println!(
                "Display recovery log ({}, last {} lines):",
                recovery_log_path.display(),
                recovery_log.len()
            );
            for line in &recovery_log {
                cli_println!("  {line}");
            }
        }
    }
    Ok(0)
}

pub(super) fn cmd_vdev(args: &mut Vec<String>, as_json: bool, pipe_name: &str, config: &HostConfig, explicit_data_dir: bool) -> Result<u8> {
    let action = args.get(1).map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "status".to_string());
    if args.len() > 2 {
        bail!("Usage: piulink-host vdev [status|create-vdd|disable-vdd|install-vdd|install-mic] [--json]");
    }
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
            let warnings = load_driver_install_warnings(config, explicit_data_dir);
            if as_json {
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "localAccessRunning": local_access_running,
                        "virtualDevices": status,
                        "driverInstallWarnings": warnings,
                    }))?
                );
            } else {
                cli_println!(
                    "Virtual Display (MttVDD): installed={} enabled={} ({})",
                    status.vdd_installed, status.vdd_enabled, status.vdd_status
                );
                cli_println!(
                    "Virtual Microphone: ready={} package={} ({})",
                    status.mic_ready, status.mic_has_package, status.mic_status
                );
                cli_println!(
                    "Virtual Speaker: ready={} | ViGEmBus: installed={}",
                    status.speaker_ready, status.vigembus_installed
                );
                for w in &warnings {
                    cli_println!("  [WARN] {w}");
                }
            }
            Ok(0)
        }
        "create-vdd" | "disable-vdd" | "install-vdd" | "install-mic" | "install-speaker" => {
            #[cfg(windows)]
            {
                let action_name = match action.as_str() {
                    "create-vdd" => "createVdd",
                    "disable-vdd" => "disableVdd",
                    "install-vdd" => "wingetVdd",
                    "install-mic" => "installMic",
                    "install-speaker" => "installSpeaker",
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
                    cli_println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "ok": true,
                            "action": action,
                            "message": msg,
                        }))?
                    );
                } else {
                    cli_println!("{msg}");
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
                cli_println!(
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
