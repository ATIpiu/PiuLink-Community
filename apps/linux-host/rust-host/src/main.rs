//! Pure-Rust PiuLink Linux Host CLI & Companion Daemon (`piulink-linux-host`).

use anyhow::{bail, Result};
use piulink_linux_host::auto_unlock::{
    detect_graphical_session_id, plan_idle_inhibitor, plan_loginctl_lock_query,
    plan_loginctl_unlock,
};
use piulink_linux_host::companion::{CompanionServer, CompanionServerConfig};
use piulink_linux_host::direct_invite::{resolve_direct_binary, DirectInviteRunner};
use piulink_linux_host::display::{
    build_companion_inventory, detect_displays_or_fallback, DisplayRestoreJournal,
};
use piulink_linux_host::host_state::{
    is_valid_custom_port, load_paired_fingerprints_from_file, HostStateStore, XdgPaths,
    COMPANION_PORT, DEFAULT_HTTP_PORT, MAX_CUSTOM_PORT, MIN_CUSTOM_PORT,
};
use piulink_linux_host::invite::{
    run_startup_retry_loop, InviteManager, StartupRetryOutcome,
};
use piulink_linux_host::microphone::MicrophoneManager;
use piulink_linux_host::ssh_approval::SshApprovalManager;
use piulink_linux_host::sunshine_control::{LifecycleAction, SunshineController};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn handle_shutdown_signal(_sig: i32) {
    SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
}

#[cfg(unix)]
fn install_shutdown_signal_handlers() {
    extern "C" {
        fn signal(sig: i32, handler: usize) -> usize;
    }
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    unsafe {
        signal(SIGINT, handle_shutdown_signal as *const () as usize);
        signal(SIGTERM, handle_shutdown_signal as *const () as usize);
    }
}

#[cfg(not(unix))]
fn install_shutdown_signal_handlers() {}

fn shutdown_requested() -> bool {
    SHUTDOWN_REQUESTED.load(Ordering::Acquire)
}

#[derive(Debug, Default)]
struct GlobalOpts {
    companion_port: Option<u16>,
    data_dir: Option<PathBuf>,
    authorized_keys: Option<PathBuf>,
    json: bool,
    bind_loopback: bool,
    allow_insecure_loopback: bool,
    serve_duration_ms: Option<u64>,
}

fn print_help() {
    println!(
        "PiuLink Host Linux {VERSION} (Pure Rust)\n\
         \n\
         Usage:\n\
           piulink-linux-host [GLOBAL OPTIONS] <COMMAND> [ARGS]\n\
         \n\
         Global Options:\n\
           --companion-port <port>   Companion TCP port (default: {COMPANION_PORT})\n\
           --data-dir <dir>          Override XDG data/config/state directory\n\
           --authorized-keys <path>  Override OpenSSH authorized_keys path (default: ~/.ssh/authorized_keys)\n\
           --loopback                Bind Companion server to 127.0.0.1 only\n\
           --allow-insecure-loopback Allow unauthenticated loopback access to protected Companion routes (dev/tests only)\n\
           --json                    Force structured JSON output\n\
           -h, --help                Show this help\n\
           --version                 Show version\n\
         \n\
         Commands:\n\
           serve                     Start TCP Companion server (Marker 0x02/0x03 + HTTP/1.1)\n\
           status                    Show host identity, ports, invite, display & device status\n\
           doctor                    Run Linux host environment diagnostics\n\
           displays                  Inspect detected X11/Niri displays & Companion inventory\n\
           port                      Show active, configured, and derived streaming ports\n\
           set-port <default|port>   Persist custom HTTP port ({MIN_CUSTOM_PORT}-{MAX_CUSTOM_PORT}) and update sunshine.conf\n\
           invite [subcommand]       Manage invite link: status | enable | rotate | disable | service [url|official] | public-direct [on|off]\n\
           repair-desktop            Clear pending display recovery journal and show restore plan\n\
           ssh [subcommand]          Manage OpenSSH approvals: pending | approve <id> <fp> | list | add <key> | remove <fp>\n\
           mic [status|plan]         Inspect PipeWire/PulseAudio virtual microphone plan & state\n\
           unlock [plan <session>]   Show loginctl unlock & systemd-inhibit command plan"
    );
}

fn parse_global_and_command(raw_args: &[String]) -> Result<(GlobalOpts, Vec<String>)> {
    let mut opts = GlobalOpts::default();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < raw_args.len() {
        match raw_args[i].as_str() {
            "--json" => opts.json = true,
            "--loopback" => opts.bind_loopback = true,
            "--allow-insecure-loopback" => opts.allow_insecure_loopback = true,
            "--companion-port" => {
                i += 1;
                let Some(val) = raw_args.get(i) else {
                    bail!("--companion-port requires a port number");
                };
                opts.companion_port = Some(val.parse()?);
            }
            "--data-dir" => {
                i += 1;
                let Some(val) = raw_args.get(i) else {
                    bail!("--data-dir requires a path");
                };
                opts.data_dir = Some(PathBuf::from(val));
            }
            "--authorized-keys" => {
                i += 1;
                let Some(val) = raw_args.get(i) else {
                    bail!("--authorized-keys requires a path");
                };
                opts.authorized_keys = Some(PathBuf::from(val));
            }
            "--serve-duration-ms" => {
                i += 1;
                let Some(val) = raw_args.get(i) else {
                    bail!("--serve-duration-ms requires a millisecond value");
                };
                opts.serve_duration_ms = Some(val.parse()?);
            }
            other => rest.push(other.to_string()),
        }
        i += 1;
    }
    Ok((opts, rest))
}

fn current_username() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "piulink".to_string())
}

fn current_hostname() -> String {
    if let Ok(name) = std::env::var("HOSTNAME").or_else(|_| std::env::var("COMPUTERNAME")) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    for path in ["/proc/sys/kernel/hostname", "/etc/hostname"] {
        if let Ok(raw) = std::fs::read_to_string(path) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    "linux-host".to_string()
}

fn print_value<T: serde::Serialize>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn run() -> Result<()> {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let (opts, cmd) = parse_global_and_command(&raw_args)?;

    if cmd.is_empty() || matches!(cmd[0].as_str(), "-h" | "--help") {
        print_help();
        return Ok(());
    }
    if cmd[0] == "--version" {
        println!("{VERSION}");
        return Ok(());
    }

    let paths = match opts.data_dir {
        Some(dir) => XdgPaths::from_root(dir),
        None => XdgPaths::resolve(None)?,
    };
    let mut store = HostStateStore::open(paths.clone())?;
    let companion_port = opts.companion_port.unwrap_or(store.data().companion_port);
    let sunshine = SunshineController::new(
        paths.sunshine_conf_file(),
        paths.data_dir.join("engine-auth"),
    );

    let cmd_slices: Vec<&str> = cmd.iter().map(String::as_str).collect();
    match cmd_slices.as_slice() {
        ["serve"] => {
            install_shutdown_signal_handlers();
            let displays = detect_displays_or_fallback();
            let ip = if opts.bind_loopback {
                IpAddr::V4(Ipv4Addr::LOCALHOST)
            } else {
                IpAddr::V6(Ipv6Addr::UNSPECIFIED)
            };
            let bind_addr = SocketAddr::new(ip, companion_port);
            let auth_keys_path = opts
                .authorized_keys
                .clone()
                .or_else(|| SshApprovalManager::default_authorized_keys_path().ok());
            let mut server = match run_startup_retry_loop(
                &SHUTDOWN_REQUESTED,
                5,
                Duration::from_millis(200),
                |_| {
                    CompanionServer::start(
                        bind_addr,
                        CompanionServerConfig {
                            host_fingerprint: store.host_fingerprint().to_string(),
                            ssh_port: store.data().ssh_port,
                            username: current_username(),
                            displays: displays.clone(),
                            allow_insecure_loopback: opts.allow_insecure_loopback,
                            host_cert_pem: Some(store.tls_identity().cert_pem.clone()),
                            host_key_pem: Some(store.tls_identity().key_pem.clone()),
                            paired_fingerprints: store.paired_fingerprints(),
                            selected_display_id: None,
                            display_journal_path: Some(paths.display_journal_file()),
                            ssh_pending_path: Some(paths.ssh_pending_file()),
                            ssh_authorized_keys_path: auth_keys_path.clone(),
                            microphone_state_path: Some(paths.microphone_state_file()),
                            host_state_path: Some(paths.host_state_file()),
                        },
                    )
                },
            ) {
                StartupRetryOutcome::Ready(server) => server,
                StartupRetryOutcome::Stopped => return Ok(()),
                StartupRetryOutcome::Exhausted(err) => return Err(err),
            };
            server.set_display_refresher(detect_displays_or_fallback);
            let direct_exe = resolve_direct_binary(&paths);
            let mut direct_runner = DirectInviteRunner::spawn(paths.clone(), direct_exe);
            let bound = server.local_addr();
            if opts.json {
                print_value(&serde_json::json!({
                    "status": "listening",
                    "address": bound.to_string(),
                    "fingerprint": store.host_fingerprint(),
                }))?;
            } else {
                println!(
                    "piulink-linux-host Companion listening on {} (fp={})",
                    bound,
                    store.host_fingerprint()
                );
            }
            let state_file = paths.host_state_file();
            let mut last_state_mtime = std::fs::metadata(&state_file)
                .ok()
                .and_then(|m| m.modified().ok());
            let mut last_reload_check = Instant::now();
            let deadline = opts
                .serve_duration_ms
                .map(|ms| Instant::now() + Duration::from_millis(ms));
            let sleep_step = if deadline.is_some() {
                Duration::from_millis(50)
            } else {
                Duration::from_millis(250)
            };
            loop {
                if shutdown_requested() {
                    break;
                }
                if let Some(end) = deadline {
                    if Instant::now() >= end {
                        break;
                    }
                }
                if !server.is_alive() {
                    bail!("Companion accept loop terminated unexpectedly.");
                }
                if last_reload_check.elapsed() >= Duration::from_secs(1) {
                    last_reload_check = Instant::now();
                    let current_mtime = std::fs::metadata(&state_file)
                        .ok()
                        .and_then(|m| m.modified().ok());
                    if current_mtime != last_state_mtime {
                        if let Ok(fps) = load_paired_fingerprints_from_file(&state_file) {
                            server.set_paired_fingerprints(fps);
                            last_state_mtime = current_mtime;
                        }
                    }
                }
                std::thread::sleep(sleep_step);
            }
            direct_runner.stop();
            server.stop();
        }
        ["status"] => {
            let displays = detect_displays_or_fallback();
            let journal = DisplayRestoreJournal::new(paths.display_journal_file());
            let invite = InviteManager::status(&store);
            let data = store.data();
            let payload = serde_json::json!({
                "version": VERSION,
                "platform": "linux",
                "host": current_hostname(),
                "fingerprint": data.host_fingerprint,
                "companionPort": companion_port,
                "httpPort": data.active_http_port(),
                "configuredPort": data.configured_http_port(),
                "customPort": data.custom_port,
                "derivedPorts": data.derived_ports(),
                "restartRequired": data.restart_required(),
                "invite": invite,
                "pairedDevices": data.devices.len(),
                "displayCount": displays.len(),
                "pendingDisplayRecovery": journal.load_pending().is_some(),
                "dataDir": paths.data_dir,
            });
            if opts.json {
                print_value(&payload)?;
            } else {
                println!("PiuLink Linux Host {VERSION}");
                println!("  Fingerprint : {}", data.host_fingerprint);
                println!("  HTTP Port   : {} (companion {})", data.configured_http_port(), companion_port);
                println!("  Invite      : {}", if invite.enabled { "enabled" } else { "disabled" });
                println!("  Displays    : {}", displays.len());
                println!("  Data Dir    : {}", paths.data_dir.display());
            }
        }
        ["doctor"] => {
            let displays = detect_displays_or_fallback();
            let sunshine_cfg = sunshine.read_config().unwrap_or_default();
            let uinput_writable = std::fs::OpenOptions::new()
                .write(true)
                .open("/dev/uinput")
                .is_ok();
            let tailscale_up = std::path::Path::new("/sys/class/net/tailscale0/operstate").exists();
            let report = serde_json::json!({
                "host": current_hostname(),
                "platform": "linux",
                "version": VERSION,
                "fingerprint": store.host_fingerprint(),
                "companionPort": companion_port,
                "httpPort": store.data().active_http_port(),
                "configuredPort": store.data().configured_http_port(),
                "sunshineConfPort": sunshine_cfg.configured_port(),
                "sunshineConfExists": paths.sunshine_conf_file().exists(),
                "displays": displays,
                "inputDeviceWritable": uinput_writable,
                "tailscale": tailscale_up,
                "ssh": {
                    "username": current_username(),
                    "port": store.data().ssh_port,
                },
                "allowPublicDirect": store.data().allow_public_direct,
                "inviteEnabled": InviteManager::status(&store).enabled,
                "systemdRestartPlan": SunshineController::plan_systemd_action(LifecycleAction::Restart),
                "dataDirectory": paths.data_dir,
            });
            print_value(&report)?;
        }
        ["displays"] => {
            let displays = detect_displays_or_fallback();
            let inv = build_companion_inventory(&displays, None);
            if opts.json {
                print_value(&inv)?;
            } else {
                for d in &displays {
                    println!(
                        "[{}] {} ({}) {}x{}@{}Hz primary={} virtual={}",
                        d.capture_index,
                        d.device_id,
                        d.name,
                        d.width,
                        d.height,
                        d.refresh_rate,
                        d.is_primary,
                        d.is_virtual
                    );
                }
            }
        }
        ["port"] => {
            let data = store.data();
            let report = serde_json::json!({
                "httpPort": data.active_http_port(),
                "configuredPort": data.configured_http_port(),
                "customPort": data.custom_port,
                "defaultPort": DEFAULT_HTTP_PORT,
                "derivedPorts": data.derived_ports(),
                "restartRequired": data.restart_required(),
            });
            if opts.json {
                print_value(&report)?;
            } else {
                println!(
                    "HTTP Port: {} (default {}, admin {}, companion {})",
                    data.configured_http_port(),
                    DEFAULT_HTTP_PORT,
                    data.derived_ports().admin,
                    companion_port
                );
            }
        }
        ["set-port", "default"] => {
            store.set_custom_port(None)?;
            let persisted = sunshine.persist_port(None)?;
            let report = serde_json::json!({
                "configuredPort": store.data().configured_http_port(),
                "sunshineConfPort": persisted,
                "customPort": store.data().custom_port,
                "derivedPorts": store.data().derived_ports(),
            });
            print_value(&report)?;
        }
        ["set-port", raw_port] => {
            let port: u16 = raw_port.parse().map_err(|_| {
                anyhow::anyhow!(
                    "Port must be between {MIN_CUSTOM_PORT} and {MAX_CUSTOM_PORT} or 'default'."
                )
            })?;
            if !is_valid_custom_port(port) {
                bail!(
                    "Port must be between {MIN_CUSTOM_PORT} and {MAX_CUSTOM_PORT} without overlapping PiuLink service ports (48011/48012)."
                );
            }
            store.set_custom_port(Some(port))?;
            let persisted = sunshine.persist_port(Some(port))?;
            let report = serde_json::json!({
                "configuredPort": store.data().configured_http_port(),
                "sunshineConfPort": persisted,
                "customPort": store.data().custom_port,
                "derivedPorts": store.data().derived_ports(),
            });
            print_value(&report)?;
        }
        ["invite"] | ["invite", "status"] => {
            print_value(&InviteManager::status(&store))?;
        }
        ["invite", "enable"] => {
            let (link, payload) = InviteManager::enable(&mut store)?;
            if opts.json {
                print_value(&serde_json::json!({ "link": link, "registration": payload }))?;
            } else {
                println!("{link}");
            }
        }
        ["invite", "rotate"] => {
            let (link, payload) = InviteManager::rotate(&mut store)?;
            if opts.json {
                print_value(&serde_json::json!({ "link": link, "registration": payload }))?;
            } else {
                println!("{link}");
            }
        }
        ["invite", "disable"] => {
            InviteManager::disable(&mut store)?;
            if opts.json {
                print_value(&serde_json::json!({ "enabled": false }))?;
            } else {
                println!("Invite disabled. Previous invitation expires within 90 seconds.");
            }
        }
        ["invite", "service"] => {
            println!("{}", store.data().invite.service_url);
        }
        ["invite", "service", url] => {
            let normalized = InviteManager::set_service(&mut store, url)?;
            if opts.json {
                print_value(&serde_json::json!({ "serviceUrl": normalized }))?;
            } else {
                println!("{normalized}");
            }
        }
        ["invite", "public-direct"] => {
            print_value(&serde_json::json!({
                "allowPublicDirect": store.data().allow_public_direct
            }))?;
        }
        ["invite", "public-direct", flag @ ("on" | "off" | "true" | "false")] => {
            let enabled = matches!(*flag, "on" | "true");
            store.set_allow_public_direct(enabled)?;
            print_value(&serde_json::json!({
                "allowPublicDirect": store.data().allow_public_direct
            }))?;
        }
        ["repair-desktop"] => {
            let journal = DisplayRestoreJournal::new(paths.display_journal_file());
            let report = journal.repair_desktop()?;
            if opts.json {
                print_value(&report)?;
            } else {
                println!("{}", report.message);
            }
        }
        ["repair-desktop", "--dry-run"] => {
            let journal = DisplayRestoreJournal::new(paths.display_journal_file());
            let report = journal.repair_desktop_dry_run()?;
            if opts.json {
                print_value(&report)?;
            } else {
                println!("{}", report.message);
            }
        }
        ["ssh"] | ["ssh", "list"] => {
            let auth_path = match opts.authorized_keys {
                Some(p) => p,
                None => SshApprovalManager::default_authorized_keys_path()?,
            };
            let mgr = SshApprovalManager::new(paths.ssh_pending_file(), auth_path);
            print_value(&mgr.list_authorized_keys()?)?;
        }
        ["ssh", "pending"] => {
            let auth_path = match opts.authorized_keys {
                Some(p) => p,
                None => SshApprovalManager::default_authorized_keys_path()?,
            };
            let mgr = SshApprovalManager::new(paths.ssh_pending_file(), auth_path);
            print_value(&mgr.pending())?;
        }
        ["ssh", "approve", id, fp] => {
            let auth_path = match opts.authorized_keys {
                Some(p) => p,
                None => SshApprovalManager::default_authorized_keys_path()?,
            };
            let mgr = SshApprovalManager::new(paths.ssh_pending_file(), auth_path);
            let entry = mgr.approve(id, fp)?;
            print_value(&entry)?;
        }
        ["ssh", "add", key @ ..] if !key.is_empty() => {
            let auth_path = match opts.authorized_keys {
                Some(p) => p,
                None => SshApprovalManager::default_authorized_keys_path()?,
            };
            let mgr = SshApprovalManager::new(paths.ssh_pending_file(), auth_path);
            let entry = mgr.add_authorized_key(&key.join(" "))?;
            print_value(&entry)?;
        }
        ["ssh", "remove", fp] => {
            let auth_path = match opts.authorized_keys {
                Some(p) => p,
                None => SshApprovalManager::default_authorized_keys_path()?,
            };
            let mgr = SshApprovalManager::new(paths.ssh_pending_file(), auth_path);
            let removed = mgr.remove_authorized_key(fp)?;
            print_value(&serde_json::json!({ "removed": removed }))?;
        }
        ["mic"] | ["mic", "status"] | ["mic", "plan"] => {
            let mgr = MicrophoneManager::open(paths.microphone_state_file())?;
            let payload = serde_json::json!({
                "state": mgr.state(),
                "setupCommands": mgr.plan_setup_commands(),
                "pacatCommand": mgr.plan_pacat_command(),
            });
            print_value(&payload)?;
        }
        ["unlock"] | ["unlock", "plan"] => {
            let session = detect_graphical_session_id().unwrap_or_else(|| "auto".to_string());
            let payload = serde_json::json!({
                "lockQuery": plan_loginctl_lock_query(&session)?,
                "unlockCommand": plan_loginctl_unlock(&session)?,
                "idleInhibitor": plan_idle_inhibitor("Active PiuLink remote session", &["piulink-linux-host", "serve"]),
            });
            print_value(&payload)?;
        }
        ["unlock", "plan", session] => {
            let payload = serde_json::json!({
                "lockQuery": plan_loginctl_lock_query(session)?,
                "unlockCommand": plan_loginctl_unlock(session)?,
                "idleInhibitor": plan_idle_inhibitor("Active PiuLink remote session", &["piulink-linux-host", "serve"]),
            });
            print_value(&payload)?;
        }
        _ => {
            bail!("Unknown command: {}. Run with --help.", cmd.join(" "));
        }
    }

    Ok(())
}

fn main() -> ExitCode {
    let as_json = std::env::args().skip(1).any(|a| a == "--json");
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if as_json {
                let _ = serde_json::to_string_pretty(&serde_json::json!({ "error": err.to_string() }))
                    .map(|s| println!("{s}"));
            } else {
                eprintln!("error: {err}");
            }
            ExitCode::from(1)
        }
    }
}
