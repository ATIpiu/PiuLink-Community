//! Pure-Rust PiuLink Linux Host CLI & Companion Daemon (`piulink-linux-host`).
//!
//! Host backend of the single pure-Rust PiuLink Linux Integrated Suite.

use anyhow::{bail, Context, Result};

mod mcp;
use piulink_linux_host::auto_unlock::{
    detect_graphical_session_id, plan_idle_inhibitor, plan_loginctl_lock_query,
    plan_loginctl_unlock,
};
use piulink_linux_host::companion::{CompanionServer, CompanionServerConfig};
use piulink_linux_host::direct_invite::{resolve_direct_binary, DirectInviteRunner};
use piulink_linux_host::display::{
    build_companion_inventory, create_virtual_display, detect_displays_or_fallback,
    remove_virtual_display, virtual_display_status, DisplayRestoreJournal,
};
use piulink_linux_host::host_state::{
    append_host_log, derive_remote_code, format_remote_code, is_valid_custom_port,
    load_paired_fingerprints_from_file, open_host_log_append, try_load_host_tls_identity,
    write_atomic_private, HostStateStore, XdgPaths, COMPANION_PORT, DEFAULT_HTTP_PORT,
    MAX_CUSTOM_PORT, MIN_CUSTOM_PORT,
};
use piulink_linux_host::internal_media;
use piulink_linux_host::invite::{
    run_startup_retry_loop, InviteManager, StartupRetryOutcome,
};
use piulink_linux_host::microphone::MicrophoneManager;
use piulink_linux_host::ssh_approval::SshApprovalManager;
use piulink_linux_host::host_control::{
    ensure_default_apps_file, find_binary_in_path, load_or_default_apps, read_session_mode,
    render_systemd_user_unit, resolve_stream_host_binary, validate_gamepad_mode,
    validate_headless_size, validate_on_off, write_session_mode, LifecycleAction,
    HostController, SYSTEMD_USER_UNIT,
};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn generate_local_approval_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn read_local_approval_token(paths: &XdgPaths) -> Result<String> {
    let path = paths.state_dir.join("approval-token");
    let raw = std::fs::read_to_string(&path)
        .with_context(|| format!("read local approval token {}", path.display()))?;
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        bail!("local approval token file {} is empty", path.display());
    }
    Ok(trimmed)
}

/// Notifies the running local Companion daemon to terminate active streaming,
/// microphone, file transfer, display-lease, and terminal sessions for either a
/// specific peer fingerprint (`Some(fp)`) or all peers (`None`).
///
/// Returns `true` only when the live daemon confirmed active sessions were
/// disconnected; returns `false` when no daemon is reachable or disconnection failed.
fn notify_running_host_disconnect(
    paths: &XdgPaths,
    companion_port: u16,
    fingerprint: Option<&str>,
) -> bool {
    let Ok(token) = read_local_approval_token(paths) else {
        return false;
    };
    let url = format!("http://127.0.0.1:{companion_port}/v1/sessions/disconnect");
    let payload = match fingerprint.map(str::trim).filter(|s| !s.is_empty()) {
        Some(fp) => serde_json::json!({
            "scope": "peer",
            "fingerprint": fp.to_ascii_uppercase(),
        }),
        None => serde_json::json!({ "scope": "all" }),
    };
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(3)))
        .proxy(None)
        .build()
        .new_agent();
    let Ok(mut resp) = agent
        .post(&url)
        .header("X-PiuLink-Local-Token", &token)
        .send_json(payload)
    else {
        return false;
    };
    resp.body_mut()
        .read_json::<serde_json::Value>()
        .ok()
        .and_then(|v| v.get("disconnected").and_then(|b| b.as_bool()))
        .unwrap_or(false)
}

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

fn apply_access_password(
    store: &mut piulink_linux_host::host_state::HostStateStore,
    paths: &XdgPaths,
    companion_port: u16,
    json_output: bool,
    pw: &str,
) -> Result<()> {
    let char_len = pw.chars().count();
    if !(8..=128).contains(&char_len)
        || pw.chars().all(char::is_whitespace)
        || pw.chars().any(char::is_control)
    {
        bail!("Access password must be 8..=128 characters, not all whitespace, and contain no control characters.");
    }
    let hash = piulink_linux_host::host_state::hash_access_password(pw);
    store.set_access_password_hash(Some(hash))?;
    if !store.data().invite.enabled {
        let _ = InviteManager::enable(store);
    }
    let disconnected = notify_running_host_disconnect(paths, companion_port, None);
    if json_output {
        print_value(&serde_json::json!({
            "configured": true,
            "disconnected": disconnected,
        }))?;
    } else {
        println!("Host access password updated (disconnected={disconnected}).");
    }
    Ok(())
}

#[cfg(unix)]
extern "C" fn handle_shutdown_signal(_sig: libc::c_int) {
    SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
}

#[cfg(unix)]
fn install_shutdown_signal_handlers() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = handle_shutdown_signal as *const () as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = libc::SA_RESTART;
        libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
        libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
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
    bin_dir: Option<PathBuf>,
    json: bool,
    bind_loopback: bool,
    allow_insecure_loopback: bool,
    serve_duration_ms: Option<u64>,
}

fn print_help() {
    println!(
        "PiuLink Host Linux {VERSION} (Pure Rust — Integrated Suite Backend)\n\
         \n\
         Usage:\n\
           piulink-linux-host [GLOBAL OPTIONS] <COMMAND> [ARGS]\n\
         \n\
         Global Options:\n\
           --companion-port <port>   Companion TCP port (default: {COMPANION_PORT})\n\
           --data-dir <dir>          Override XDG data/config/state directory\n\
           --authorized-keys <path>  Override OpenSSH authorized_keys path (default: ~/.ssh/authorized_keys)\n\
           --bin-dir <dir>           Source binary directory for install-user\n\
           --loopback                Bind Companion server to 127.0.0.1 only\n\
           --allow-insecure-loopback Allow unauthenticated loopback access to protected Companion routes (dev/tests only)\n\
           --json                    Force structured JSON output\n\
           -h, --help                Show this help\n\
           --version                 Show version\n\
         \n\
         Commands:\n\
           run                       Start pure-Rust piulink-stream-host + Companion server (systemd entrypoint)\n\
           serve                     Start TCP Companion server (Marker 0x02/0x03 + HTTP/1.1) only\n\
           setup [desktop|niri|headless]\n\
                                     Configure session mode and initialize host defaults\n\
           status                    Show host identity, ports, session mode, invite, display & device status\n\
           doctor                    Run Linux host environment diagnostics (JSON)\n\
           mcp                       Run built-in stdio MCP JSON-RPC 2.0 server (read-only diagnostic tools)\n\
           displays                  Inspect detected X11/Niri displays & Companion inventory\n\
           apps                      List configured streaming applications\n\
           peers | clients           List paired client devices\n\
           access-password [status|set [<pw>|--stdin]|clear]\n\
                                     Manage host device-access password (reads --stdin or PIULINK_ACCESS_PASSWORD when <pw> omitted)\n\
           password rotate-temp      Rotate the 6-character temporary access password\n\
           password set-temp [<pw>|--stdin]\n\
                                     Set the temporary access password (prefer --stdin to avoid argv exposure)\n\
           port                      Show active, configured, and derived streaming ports\n\
           set-port <default|port>   Persist custom HTTP port ({MIN_CUSTOM_PORT}-{MAX_CUSTOM_PORT}) and update config\n\
           invite [subcommand]       Manage invite link: status | enable | rotate | disable | service [url|official] | public-direct [on|off]\n\
           invite-off                Disable active invite link (alias for 'invite disable')\n\
           invite-service [url|official]\n\
                                     Show or update invite rendezvous service URL\n\
           public-direct [on|off]    Show or toggle public direct connections\n\
           ssh [subcommand]          Manage OpenSSH approvals: pending | approve <id> <fp> | list | add <key> | remove <fp>\n\
           ssh-pending               List pending SSH authorization requests\n\
           ssh-approve <id> <fp>     Approve a pending SSH authorization request\n\
           headless-size [WxH]       Show or set headless resolution (default 1920x1080)\n\
           gamepad [mode]            Show or set virtual gamepad mode (auto|xone|ds5|switch|off)\n\
           microphone [on|off]       Show or toggle virtual microphone bridge\n\
           capture-output            Print active capture output identifier\n\
           capture-index             Print active capture display index\n\
           repair-desktop [--dry-run] Clear pending display recovery journal and show restore plan\n\
           mic [status|plan]         Inspect PipeWire/PulseAudio virtual microphone plan & state\n\
           unlock [plan <session>]   Show loginctl unlock & systemd-inhibit command plan\n\
           install-user [--bin-dir <dir>]\n\
                                     Install systemd user service (piulink-host.service) and binaries"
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
            "--bin-dir" => {
                i += 1;
                let Some(val) = raw_args.get(i) else {
                    bail!("--bin-dir requires a directory path");
                };
                opts.bin_dir = Some(PathBuf::from(val));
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

fn probe_systemd_user_env_var(key: &str) -> Option<String> {
    let out = Command::new("systemctl")
        .args(["--user", "show-environment"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let prefix = format!("{key}=");
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(val) = line.strip_prefix(&prefix) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn probe_loginctl_graphical_session() -> (Option<String>, bool) {
    let user = current_username();
    let Ok(list) = Command::new("loginctl")
        .args(["list-sessions", "--no-legend"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return (None, false);
    };
    if !list.status.success() {
        return (None, false);
    }
    let mut detected_type: Option<String> = None;
    let mut locked = false;
    for line in String::from_utf8_lossy(&list.stdout).lines() {
        let mut cols = line.split_whitespace();
        let Some(sid) = cols.next() else { continue };
        let _uid = cols.next();
        let Some(sname) = cols.next() else { continue };
        if sname != user {
            continue;
        }
        let Ok(show) = Command::new("loginctl")
            .args([
                "show-session",
                sid,
                "-p",
                "Class",
                "-p",
                "Type",
                "-p",
                "LockedHint",
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        else {
            continue;
        };
        if !show.status.success() {
            continue;
        }
        let text = String::from_utf8_lossy(&show.stdout);
        let mut class = "";
        let mut stype = "";
        let mut is_locked = false;
        for prop in text.lines() {
            if let Some(v) = prop.strip_prefix("Class=") {
                class = v.trim();
            } else if let Some(v) = prop.strip_prefix("Type=") {
                stype = v.trim();
            } else if let Some(v) = prop.strip_prefix("LockedHint=") {
                is_locked = v.trim().eq_ignore_ascii_case("yes");
            }
        }
        if class == "user" && matches!(stype, "wayland" | "x11") {
            detected_type = Some(stype.to_string());
            locked = is_locked;
            break;
        }
    }
    (detected_type, locked)
}

fn detect_environment_probes(session_mode: &str, paths: &XdgPaths) -> serde_json::Value {
    let wayland_display = std::env::var("WAYLAND_DISPLAY")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| probe_systemd_user_env_var("WAYLAND_DISPLAY"));
    let x11_display = std::env::var("DISPLAY")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| probe_systemd_user_env_var("DISPLAY"));
    let niri_socket = std::env::var("NIRI_SOCKET")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| probe_systemd_user_env_var("NIRI_SOCKET"));
    let (loginctl_type, screen_locked) = probe_loginctl_graphical_session();
    let is_wayland = wayland_display.is_some()
        || loginctl_type.as_deref() == Some("wayland")
        || std::env::var("XDG_SESSION_TYPE")
            .ok()
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case("wayland"));
    let capture_backend = if session_mode == "headless" {
        "headless"
    } else if session_mode == "niri" || niri_socket.is_some() {
        "niri"
    } else if is_wayland {
        "wayland-portal-pipewire"
    } else {
        "x11"
    };
    let uinput_writable = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/uinput")
        .is_ok();
    let input_backend = if is_wayland {
        if uinput_writable {
            "wayland-portal+uinput"
        } else {
            "wayland-portal"
        }
    } else if uinput_writable {
        "xtest+uinput"
    } else {
        "xtest"
    };
    let input_hint: Option<&'static str> = if uinput_writable {
        None
    } else {
        Some("当前用户暂无 /dev/uinput 写权限；Wayland 下将优先通过 RemoteDesktop 门户注入键鼠，如需回退或锁屏输入可将当前用户加入 input 组（sudo usermod -aG input $USER 并重新登录）。")
    };
    let portal_token_path = paths.state_dir.join("wayland-portal-restore-token");
    let portal_token_exists = std::fs::read_to_string(&portal_token_path)
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let pactl_available = find_binary_in_path("pactl").is_some();
    let pacat_available = find_binary_in_path("pacat").is_some();
    let wpctl_available = find_binary_in_path("wpctl").is_some();
    let pipewire_available = Path::new("/usr/lib/x86_64-linux-gnu/libpipewire-0.3.so.0").exists()
        || Path::new("/usr/lib/aarch64-linux-gnu/libpipewire-0.3.so.0").exists()
        || find_binary_in_path("pw-record").is_some()
        || pactl_available;
    let vaapi_available = Path::new("/dev/dri/renderD128").exists()
        && (Path::new("/usr/lib/x86_64-linux-gnu/libva.so.2").exists()
            || Path::new("/usr/lib/aarch64-linux-gnu/libva.so.2").exists());
    let stream_host_bin = resolve_stream_host_binary();
    let ffmpeg_available = find_binary_in_path("ffmpeg").is_some();
    let gstreamer_available = find_binary_in_path("gst-launch-1.0").is_some();
    let vdd = virtual_display_status();
    let vmic_ready = pipewire_available && pactl_available && pacat_available;
    let vmic_install_cmd = "sudo apt install -y pipewire-pulse pulseaudio-utils";
    let virtual_microphone = serde_json::json!({
        "available": vmic_ready,
        "ready": vmic_ready,
        "pactlAvailable": pactl_available,
        "pacatAvailable": pacat_available,
        "wpctlAvailable": wpctl_available,
        "message": if vmic_ready {
            "PipeWire / PulseAudio 虚拟麦克风依赖已就绪（pactl + pacat）"
        } else {
            "未检测到 pactl / pacat 或 PipeWire-Pulse 服务，安装 pulseaudio-utils 与 pipewire-pulse 后可启用远端虚拟麦克风"
        },
        "installCommand": vmic_install_cmd,
    });
    let vspeaker_ready = pipewire_available && pactl_available;
    let vspeaker_setup_cmd = "pactl load-module module-null-sink sink_name=piulink_virtual_speaker sink_properties=device.description=PiuLink_Virtual_Speaker";
    let virtual_speaker = serde_json::json!({
        "available": vspeaker_ready,
        "ready": vspeaker_ready,
        "pactlAvailable": pactl_available,
        "message": if vspeaker_ready {
            "支持通过 PipeWire / PulseAudio (module-null-sink) 创建虚拟扬声器输出"
        } else {
            "未检测到 pactl 或 PipeWire-Pulse 音频服务，安装 pipewire-pulse 与 pulseaudio-utils 后可启用无头虚拟扬声器"
        },
        "installCommand": vmic_install_cmd,
        "setupCommand": vspeaker_setup_cmd,
    });

    serde_json::json!({
        "sessionMode": session_mode,
        "sessionType": loginctl_type.unwrap_or_else(|| if is_wayland { "wayland".to_string() } else { "x11".to_string() }),
        "captureBackend": capture_backend,
        "inputBackend": input_backend,
        "inputDeviceWritable": uinput_writable,
        "inputHint": input_hint,
        "uinputSetupCommand": "sudo usermod -aG input $USER",
        "screenLocked": screen_locked,
        "waylandPortalTokenExists": portal_token_exists,
        "waylandDisplay": wayland_display,
        "x11Display": x11_display,
        "pipewireAvailable": pipewire_available,
        "pactlAvailable": pactl_available,
        "pacatAvailable": pacat_available,
        "wpctlAvailable": wpctl_available,
        "vaapiAvailable": vaapi_available,
        "ffmpegAvailable": ffmpeg_available,
        "gstreamerAvailable": gstreamer_available,
        "streamHostAvailable": stream_host_bin.is_some(),
        "streamHostBinary": stream_host_bin,
        "vkmsAvailable": vdd.available,
        "vkmsActive": vdd.active,
        "vkmsInstallCommand": "sudo apt install -y linux-modules-extra-$(uname -r) && sudo modprobe vkms",
        "virtualDisplay": vdd,
        "virtualMicrophone": virtual_microphone,
        "virtualSpeaker": virtual_speaker,
    })
}

fn stop_stream_host_child(child: &mut Child) {
    #[cfg(unix)]
    {
        let pid = child.id() as libc::pid_t;
        if pid > 0 {
            unsafe {
                // Terminate the entire process group (stream-host + any ffmpeg/gst-launch children)
                // so no descendant holds onto TCP 48989/48984 after stop/restart.
                libc::kill(-pid, libc::SIGTERM);
                libc::kill(pid, libc::SIGTERM);
            }
            let deadline = Instant::now() + Duration::from_millis(1500);
            let mut leader_exited = false;
            while Instant::now() < deadline {
                match child.try_wait() {
                    Ok(Some(_)) => {
                        leader_exited = true;
                        break;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                    Err(_) => break,
                }
            }
            // Always send SIGKILL to the process group even if the leader already exited
            // so orphaned children cannot survive (ignore ESRCH when the group is gone).
            let rc = unsafe { libc::kill(-pid, libc::SIGKILL) };
            if rc == -1 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() != Some(libc::ESRCH) {
                    append_host_log(&format!("warning: kill(-{pid}, SIGKILL) failed: {err}"));
                }
            }
            if leader_exited {
                return;
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn is_tcp_port_free(port: u16) -> bool {
    if port == 0 {
        return true;
    }
    std::net::TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)).is_ok()
        || std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).is_ok()
}

fn wait_for_tcp_port_available(http_port: u16, timeout: Duration) {
    let https_port = http_port.saturating_sub(5);
    let deadline = Instant::now() + timeout;
    loop {
        if is_tcp_port_free(http_port) && is_tcp_port_free(https_port) {
            return;
        }
        if Instant::now() >= deadline || shutdown_requested() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn spawn_stream_host(
    stream_host_bin: &Path,
    paths: &XdgPaths,
    http_port: u16,
    host_name: &str,
    session_mode: &str,
) -> Result<Child> {
    wait_for_tcp_port_available(http_port, Duration::from_secs(4));
    let profile_dir = paths.sunshine_dir.clone();
    std::fs::create_dir_all(&profile_dir)
        .with_context(|| format!("create stream-host profile dir {}", profile_dir.display()))?;
    let active_port_file = paths.config_dir.join("active-port");
    let _ = write_atomic_private(&active_port_file, format!("{http_port}\n").as_bytes());

    let mut cmd = Command::new(stream_host_bin);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.args([
        profile_dir.to_string_lossy().as_ref(),
        &http_port.to_string(),
        host_name,
    ]);
    if session_mode == "headless" {
        cmd.env("PIULINK_CAPTURE_SOURCE", "testsrc");
    }
    let (stdout_stdio, stderr_stdio) = match open_host_log_append() {
        Some(f) => {
            let err_f = f.try_clone().ok();
            (
                Stdio::from(f),
                err_f.map(Stdio::from).unwrap_or_else(Stdio::inherit),
            )
        }
        None => (Stdio::inherit(), Stdio::inherit()),
    };
    cmd.stdin(Stdio::null())
        .stdout(stdout_stdio)
        .stderr(stderr_stdio);
    append_host_log(&format!(
        "spawning stream-host {} on port {} (mode={})",
        stream_host_bin.display(),
        http_port,
        session_mode
    ));
    cmd.spawn()
        .with_context(|| format!("spawn {}", stream_host_bin.display()))
}

struct ManagedStreamHost {
    bin: PathBuf,
    paths: XdgPaths,
    http_port: u16,
    host_name: String,
    session_mode: String,
    child: Child,
    started_at: Instant,
    startup_retries: u32,
}

impl ManagedStreamHost {
    fn restart_for_revocation(&mut self) -> bool {
        stop_stream_host_child(&mut self.child);
        std::thread::sleep(Duration::from_millis(150));
        for attempt in 1..=3 {
            match spawn_stream_host(
                &self.bin,
                &self.paths,
                self.http_port,
                &self.host_name,
                &self.session_mode,
            ) {
                Ok(mut next_child) => {
                    std::thread::sleep(Duration::from_millis(150));
                    if let Ok(Some(status)) = next_child.try_wait() {
                        append_host_log(&format!(
                            "piulink-stream-host exited immediately after revocation restart (attempt {attempt}/3, {status}); retrying"
                        ));
                        std::thread::sleep(Duration::from_millis(300 * attempt));
                        continue;
                    }
                    self.child = next_child;
                    self.started_at = Instant::now();
                    self.startup_retries = 0;
                    return true;
                }
                Err(err) => {
                    append_host_log(&format!(
                        "failed to respawn piulink-stream-host after revocation disconnect (attempt {attempt}/3): {err}"
                    ));
                    std::thread::sleep(Duration::from_millis(300 * attempt));
                }
            }
        }
        false
    }
}

fn serve_loop(
    opts: &GlobalOpts,
    paths: &XdgPaths,
    store: &HostStateStore,
    companion_port: u16,
    stream_host: Option<ManagedStreamHost>,
) -> Result<()> {
    let stream_host_cell: Arc<Mutex<Option<ManagedStreamHost>>> = Arc::new(Mutex::new(stream_host));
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
    let local_approval_token = generate_local_approval_token();
    let approval_token_path = paths.state_dir.join("approval-token");
    write_atomic_private(&approval_token_path, local_approval_token.as_bytes())
        .with_context(|| format!("write local approval token {}", approval_token_path.display()))?;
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
                    session_authorized_fingerprints: std::collections::HashMap::new(),
                    selected_display_id: None,
                    display_journal_path: Some(paths.display_journal_file()),
                    ssh_pending_path: Some(paths.ssh_pending_file()),
                    ssh_authorized_keys_path: auth_keys_path.clone(),
                    microphone_state_path: Some(paths.microphone_state_file()),
                    host_state_path: Some(paths.host_state_file()),
                    sunshine_state_path: Some(paths.sunshine_dir.join("state.json")),
                    local_approval_token: Some(local_approval_token.clone()),
                },
            )
        },
    ) {
        StartupRetryOutcome::Ready(server) => server,
        StartupRetryOutcome::Stopped => {
            if let Ok(mut guard) = stream_host_cell.lock() {
                if let Some(mut sh) = guard.take() {
                    stop_stream_host_child(&mut sh.child);
                }
            }
            return Ok(());
        }
        StartupRetryOutcome::Exhausted(err) => {
            if let Ok(mut guard) = stream_host_cell.lock() {
                if let Some(mut sh) = guard.take() {
                    stop_stream_host_child(&mut sh.child);
                }
            }
            return Err(err);
        }
    };
    server.set_display_refresher(detect_displays_or_fallback);
    {
        let sh_cell = Arc::clone(&stream_host_cell);
        server.set_stream_disconnect_handler(move |peer_fp| {
            let mut guard = sh_cell.lock().unwrap_or_else(|e| e.into_inner());
            let Some(sh) = guard.as_mut() else {
                // Companion-only mode (`serve`) has no stream-host child to disconnect.
                return true;
            };
            append_host_log(&format!(
                "disconnecting active streaming session via stream-host restart (scope={})",
                peer_fp.unwrap_or("all")
            ));
            sh.restart_for_revocation()
        });
    }
    if store.data().has_any_password() && !store.data().invite.enabled {
        if let Ok(mut invite_store) = HostStateStore::open(paths.clone()) {
            let _ = InviteManager::enable(&mut invite_store);
        }
    }
    let direct_exe = resolve_direct_binary(paths);
    let mut direct_runner = DirectInviteRunner::spawn(paths.clone(), direct_exe);
    let bound = server.local_addr();
    append_host_log(&format!(
        "Companion listening on {bound} (fp={})",
        store.host_fingerprint()
    ));
    let stream_host_pid = stream_host_cell
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|sh| sh.child.id()));
    if opts.json {
        print_value(&serde_json::json!({
            "status": "listening",
            "address": bound.to_string(),
            "fingerprint": store.host_fingerprint(),
            "streamHostPid": stream_host_pid,
        }))?;
    } else {
        println!(
            "piulink-linux-host Companion listening on {} (fp={})",
            bound,
            store.host_fingerprint()
        );
    }
    let state_file = paths.host_state_file();
    let stream_cert_file = paths.stream_host_cert_file();
    let stream_key_file = paths.stream_host_key_file();
    let mut last_state_mtime = std::fs::metadata(&state_file)
        .ok()
        .and_then(|m| m.modified().ok());
    let mut last_stream_cert_mtime = std::fs::metadata(&stream_cert_file)
        .ok()
        .and_then(|m| m.modified().ok());
    let mut last_stream_key_mtime = std::fs::metadata(&stream_key_file)
        .ok()
        .and_then(|m| m.modified().ok());
    let mut current_fingerprint = store.host_fingerprint().to_string();
    let mut last_reload_check = Instant::now();
    let deadline = opts
        .serve_duration_ms
        .map(|ms| Instant::now() + Duration::from_millis(ms));
    let sleep_step = if deadline.is_some() {
        Duration::from_millis(50)
    } else {
        Duration::from_millis(250)
    };
    let mut exit_err: Option<anyhow::Error> = None;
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
            exit_err = Some(anyhow::anyhow!(
                "Companion accept loop terminated unexpectedly."
            ));
            break;
        }
        let pending_respawn = if let Ok(mut guard) = stream_host_cell.lock() {
            if let Some(sh) = guard.as_mut() {
                if let Ok(Some(status)) = sh.child.try_wait() {
                    if !shutdown_requested()
                        && sh.started_at.elapsed() < Duration::from_secs(5)
                        && sh.startup_retries < 3
                    {
                        sh.startup_retries += 1;
                        Some((
                            sh.bin.clone(),
                            sh.paths.clone(),
                            sh.http_port,
                            sh.host_name.clone(),
                            sh.session_mode.clone(),
                            sh.startup_retries,
                            status,
                        ))
                    } else {
                        exit_err = Some(anyhow::anyhow!(
                            "piulink-stream-host exited unexpectedly with {status}"
                        ));
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        if exit_err.is_some() {
            break;
        }
        if let Some((bin, sh_paths, http_port, host_name, session_mode, start_retry, status)) =
            pending_respawn
        {
            let mut spawned_next: Option<std::process::Child> = None;
            let mut last_spawn_err: Option<anyhow::Error> = None;
            let mut retry_num = start_retry;
            loop {
                let backoff = Duration::from_secs(u64::from(retry_num));
                append_host_log(&format!(
                    "piulink-stream-host exited early ({status}); waiting {:?} before retry {retry_num}/3",
                    backoff
                ));
                std::thread::sleep(backoff);
                if shutdown_requested() {
                    break;
                }
                match spawn_stream_host(&bin, &sh_paths, http_port, &host_name, &session_mode) {
                    Ok(next_child) => {
                        spawned_next = Some(next_child);
                        break;
                    }
                    Err(err) => {
                        append_host_log(&format!(
                            "transient spawn error for piulink-stream-host (attempt {retry_num}/3): {err}"
                        ));
                        last_spawn_err = Some(err);
                        if retry_num >= 3 {
                            break;
                        }
                        retry_num += 1;
                    }
                }
            }
            if let Some(next_child) = spawned_next {
                if let Ok(mut guard) = stream_host_cell.lock() {
                    if let Some(sh) = guard.as_mut() {
                        sh.child = next_child;
                        sh.started_at = Instant::now();
                        sh.startup_retries = retry_num;
                    } else {
                        let mut orphan = next_child;
                        stop_stream_host_child(&mut orphan);
                    }
                }
                continue;
            }
            if let Some(err) = last_spawn_err {
                if !shutdown_requested() {
                    exit_err = Some(err);
                    break;
                }
            }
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
            let cur_cert_mtime = std::fs::metadata(&stream_cert_file)
                .ok()
                .and_then(|m| m.modified().ok());
            let cur_key_mtime = std::fs::metadata(&stream_key_file)
                .ok()
                .and_then(|m| m.modified().ok());
            if cur_cert_mtime != last_stream_cert_mtime || cur_key_mtime != last_stream_key_mtime {
                if let Ok(new_identity) =
                    try_load_host_tls_identity(&stream_cert_file, &stream_key_file)
                {
                    if new_identity.fingerprint != current_fingerprint {
                        if let Err(err) = server.set_tls_identity(&new_identity) {
                            append_host_log(&format!(
                                "failed to hot-reload Companion TLS identity from {}: {err}",
                                stream_cert_file.display()
                            ));
                        } else {
                            append_host_log(&format!(
                                "hot-reloaded Companion TLS identity from {} (fp={})",
                                stream_cert_file.display(),
                                new_identity.fingerprint
                            ));
                            current_fingerprint = new_identity.fingerprint.clone();
                            let _ = HostStateStore::open(paths.clone());
                            last_state_mtime = std::fs::metadata(&state_file)
                                .ok()
                                .and_then(|m| m.modified().ok());
                        }
                    }
                    last_stream_cert_mtime = cur_cert_mtime;
                    last_stream_key_mtime = cur_key_mtime;
                }
            }
        }
        std::thread::sleep(sleep_step);
    }
    // Stop stream-host first so TCP 48989/48984 are released immediately on SIGTERM.
    if let Ok(mut guard) = stream_host_cell.lock() {
        if let Some(mut sh) = guard.take() {
            stop_stream_host_child(&mut sh.child);
        }
    }
    server.stop();
    direct_runner.stop();
    let journal = DisplayRestoreJournal::new(paths.display_journal_file());
    if exit_err.is_none() {
        if journal.load_pending().is_some() {
            if let Err(err) = journal.repair_desktop() {
                append_host_log(&format!(
                    "retaining pending display recovery journal after restore failure: {err}"
                ));
            }
        }
    } else if journal.load_pending().is_some() {
        append_host_log(
            "retaining pending display recovery journal after dirty exit so repair-desktop can restore it",
        );
    }
    if let Some(err) = exit_err {
        return Err(err);
    }
    Ok(())
}

fn handle_install_user(bin_dir: Option<&Path>, as_json: bool) -> Result<()> {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("HOME environment variable is not set."))?;
    let local_bin = home.join(".local/bin");
    let systemd_dir = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
        .join("systemd/user");
    std::fs::create_dir_all(&local_bin)?;
    std::fs::create_dir_all(&systemd_dir)?;

    let mut installed_bins = Vec::new();
    if let Some(src_dir) = bin_dir {
        for name in ["piulink-linux-host", "piulink-stream-host"] {
            let src = src_dir.join(name);
            if src.is_file() {
                let dst = local_bin.join(name);
                std::fs::copy(&src, &dst).with_context(|| {
                    format!("copy {} to {}", src.display(), dst.display())
                })?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755));
                }
                installed_bins.push(dst);
            }
        }
    }

    let exec_bin = local_bin.join("piulink-linux-host");
    let unit_path = systemd_dir.join(SYSTEMD_USER_UNIT);
    let unit_body = render_systemd_user_unit(&exec_bin);
    write_atomic_private(&unit_path, unit_body.as_bytes())?;

    let mut systemd_error: Option<String> = None;
    let reloaded = match Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) if out.status.success() => true,
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            systemd_error = Some(if err.is_empty() {
                format!("systemctl --user daemon-reload exited with {}", out.status)
            } else {
                format!("systemctl --user daemon-reload failed: {err}")
            });
            false
        }
        Err(err) => {
            systemd_error = Some(format!("systemctl --user daemon-reload failed: {err}"));
            false
        }
    };

    let enabled = if reloaded {
        match Command::new("systemctl")
            .args(["--user", "enable", "--now", SYSTEMD_USER_UNIT])
            .stdin(Stdio::null())
            .output()
        {
            Ok(out) if out.status.success() => true,
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                systemd_error = Some(if err.is_empty() {
                    format!(
                        "systemctl --user enable --now {SYSTEMD_USER_UNIT} exited with {}",
                        out.status
                    )
                } else {
                    format!("systemctl --user enable --now {SYSTEMD_USER_UNIT} failed: {err}")
                });
                false
            }
            Err(err) => {
                systemd_error = Some(format!(
                    "systemctl --user enable --now {SYSTEMD_USER_UNIT} failed: {err}"
                ));
                false
            }
        }
    } else {
        false
    };

    let report = serde_json::json!({
        "unitPath": unit_path,
        "execBin": exec_bin,
        "installedBinaries": installed_bins,
        "systemdReloaded": reloaded,
        "systemdEnabled": enabled,
        "systemdError": systemd_error,
    });
    if as_json {
        print_value(&report)?;
    } else if enabled {
        println!(
            "Installed and enabled {} (ExecStart={} run).",
            unit_path.display(),
            exec_bin.display()
        );
    } else {
        if let Some(ref err) = systemd_error {
            eprintln!("[piulink-linux-host] {err}");
        }
        println!(
            "Installed {} (ExecStart={} run). Run 'piulink-linux-host setup desktop|headless' and 'systemctl --user enable --now {}'.",
            unit_path.display(),
            exec_bin.display(),
            SYSTEMD_USER_UNIT
        );
    }
    Ok(())
}

fn redact_invite_status_json(
    invite: &piulink_linux_host::invite::InviteStatusReport,
) -> serde_json::Value {
    let redacted_link = invite
        .link
        .as_deref()
        .map(|url| url.split('#').next().unwrap_or(url));
    serde_json::json!({
        "enabled": invite.enabled,
        "allowPublicDirect": invite.allow_public_direct,
        "serviceUrl": invite.service_url,
        "serviceUrls": invite.service_urls,
        "hasActiveLink": invite.link.is_some(),
        "link": redacted_link,
        "httpPort": invite.http_port,
        "customPort": invite.custom_port,
    })
}

pub(crate) fn build_status_json(
    paths: &XdgPaths,
    store: &HostStateStore,
    companion_port: u16,
) -> serde_json::Value {
    let displays = detect_displays_or_fallback();
    let journal = DisplayRestoreJournal::new(paths.display_journal_file());
    let invite = InviteManager::status(store);
    let session_mode = read_session_mode(&paths.config_dir);
    let env_probes = detect_environment_probes(&session_mode, paths);
    let data = store.data();
    let remote_code = derive_remote_code(&data.host_id);
    serde_json::json!({
        "version": VERSION,
        "platform": "linux",
        "host": current_hostname(),
        "fingerprint": data.host_fingerprint,
        "remoteCode": remote_code,
        "remoteCodeFormatted": format_remote_code(&remote_code),
        "tempPassword": data.temp_password,
        "tempPasswordRotationMode": data.temp_password_rotation_mode.as_str(),
        "tempPasswordRotationMinutes": data.temp_password_rotation_minutes.clamp(1, 1440),
        "tempPasswordUpdatedAtEpochSecs": data.temp_password_updated_at_epoch_secs,
        "sessionMode": session_mode,
        "companionPort": companion_port,
        "httpPort": data.active_http_port(),
        "configuredPort": data.configured_http_port(),
        "customPort": data.custom_port,
        "derivedPorts": data.derived_ports(),
        "restartRequired": data.restart_required(),
        "invite": redact_invite_status_json(&invite),
        "pairedDevices": data.devices.len(),
        "displayCount": displays.len(),
        "pendingDisplayRecovery": journal.load_pending().is_some(),
        "streamHostAvailable": env_probes["streamHostAvailable"],
        "streamHostBinary": env_probes["streamHostBinary"],
        "dataDir": paths.data_dir,
    })
}

pub(crate) fn build_doctor_json(
    paths: &XdgPaths,
    store: &HostStateStore,
    sunshine: &HostController,
    companion_port: u16,
) -> serde_json::Value {
    let displays = detect_displays_or_fallback();
    let sunshine_cfg = sunshine.read_config().unwrap_or_default();
    let session_mode = read_session_mode(&paths.config_dir);
    let env_probes = detect_environment_probes(&session_mode, paths);
    let tailscale_up = std::path::Path::new("/sys/class/net/tailscale0/operstate").exists();
    let locked = env_probes["screenLocked"].as_bool().unwrap_or(false);
    let portal_token = env_probes["waylandPortalTokenExists"]
        .as_bool()
        .unwrap_or(false);
    let uinput_ok = env_probes["inputDeviceWritable"].as_bool().unwrap_or(false);
    let capture_backend = env_probes["captureBackend"].as_str().unwrap_or("x11");
    let summary = format!(
        "捕获后端={capture_backend}，锁屏={}，Wayland持久令牌={}，/dev/uinput可写={}",
        if locked { "是（需先解锁）" } else { "否" },
        if portal_token { "已保存" } else { "未授权" },
        if uinput_ok { "是" } else { "否" }
    );
    serde_json::json!({
        "host": current_hostname(),
        "platform": "linux",
        "version": VERSION,
        "fingerprint": store.host_fingerprint(),
        "sessionMode": session_mode,
        "sessionType": env_probes["sessionType"],
        "summary": summary,
        "companionPort": companion_port,
        "httpPort": store.data().active_http_port(),
        "configuredPort": store.data().configured_http_port(),
        "sunshineConfPort": sunshine_cfg.configured_port(),
        "sunshineConfExists": paths.sunshine_conf_file().exists(),
        "display": displays.first(),
        "displays": displays,
        "captureBackend": env_probes["captureBackend"],
        "inputBackend": env_probes["inputBackend"],
        "inputDeviceWritable": env_probes["inputDeviceWritable"],
        "inputHint": env_probes["inputHint"],
        "screenLocked": locked,
        "waylandPortalTokenExists": portal_token,
        "waylandDisplay": env_probes["waylandDisplay"],
        "x11Display": env_probes["x11Display"],
        "pipewireAvailable": env_probes["pipewireAvailable"],
        "vaapiAvailable": env_probes["vaapiAvailable"],
        "ffmpegAvailable": env_probes["ffmpegAvailable"],
        "gstreamerAvailable": env_probes["gstreamerAvailable"],
        "streamHostAvailable": env_probes["streamHostAvailable"],
        "streamHostBinary": env_probes["streamHostBinary"],
        "virtualDisplay": env_probes["virtualDisplay"],
        "tailscale": tailscale_up,
        "ssh": {
            "username": current_username(),
            "port": store.data().ssh_port,
        },
        "allowPublicDirect": store.data().allow_public_direct,
        "inviteEnabled": InviteManager::status(store).enabled,
        "systemdRestartPlan": HostController::plan_systemd_action(LifecycleAction::Restart),
        "dataDirectory": paths.data_dir,
    })
}

pub(crate) fn build_displays_json() -> serde_json::Value {
    let displays = detect_displays_or_fallback();
    let inv = build_companion_inventory(&displays, None);
    serde_json::to_value(inv).unwrap_or_else(|_| serde_json::json!({}))
}

pub(crate) fn build_port_json(store: &HostStateStore) -> serde_json::Value {
    let data = store.data();
    serde_json::json!({
        "httpPort": data.active_http_port(),
        "configuredPort": data.configured_http_port(),
        "customPort": data.custom_port,
        "defaultPort": DEFAULT_HTTP_PORT,
        "derivedPorts": data.derived_ports(),
        "restartRequired": data.restart_required(),
    })
}

pub(crate) fn build_apps_json(paths: &XdgPaths) -> serde_json::Value {
    let catalog = load_or_default_apps(&paths.sunshine_dir);
    serde_json::to_value(catalog).unwrap_or_else(|_| serde_json::json!({}))
}

pub(crate) fn build_peers_json(store: &HostStateStore) -> serde_json::Value {
    let peers: Vec<serde_json::Value> = store
        .data()
        .devices
        .iter()
        .map(|dev| {
            serde_json::json!({
                "name": dev.name,
                "fingerprint": dev.fingerprint,
                "trusted": dev.trusted,
                "transferReady": dev.transfer_token.is_some(),
            })
        })
        .collect();
    serde_json::json!({ "count": peers.len(), "peers": peers })
}

pub(crate) fn build_virtual_display_status_json() -> serde_json::Value {
    serde_json::to_value(virtual_display_status()).unwrap_or_else(|_| serde_json::json!({}))
}

pub(crate) fn build_mic_status_json(paths: &XdgPaths) -> Result<serde_json::Value> {
    let mgr = MicrophoneManager::open(paths.microphone_state_file())?;
    Ok(serde_json::json!({
        "state": mgr.state(),
        "setupCommands": mgr.plan_setup_commands(),
        "pacatCommand": mgr.plan_pacat_command(),
    }))
}

pub(crate) fn build_invite_status_json(store: &HostStateStore) -> serde_json::Value {
    redact_invite_status_json(&InviteManager::status(store))
}

pub(crate) fn build_unlock_plan_json(session_override: Option<&str>) -> Result<serde_json::Value> {
    let detected;
    let session = match session_override {
        Some(s) => s,
        None => {
            detected = detect_graphical_session_id().unwrap_or_else(|| "auto".to_string());
            detected.as_str()
        }
    };
    Ok(serde_json::json!({
        "lockQuery": plan_loginctl_lock_query(session)?,
        "unlockCommand": plan_loginctl_unlock(session)?,
        "idleInhibitor": plan_idle_inhibitor("Active PiuLink remote session", &["piulink-linux-host", "run"]),
    }))
}

fn run() -> Result<()> {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args.first().is_some_and(|arg| arg == "--internal-encoder") {
        return internal_media::run_ffmpeg_compat(&raw_args[1..]);
    }
    if internal_media::is_ffmpeg_compat_invocation(&raw_args) {
        return internal_media::run_ffmpeg_compat(&raw_args);
    }

    let (opts, cmd) = parse_global_and_command(&raw_args)?;

    if cmd.is_empty() || matches!(cmd[0].as_str(), "-h" | "--help") {
        print_help();
        return Ok(());
    }
    if cmd[0] == "--version" {
        println!("{VERSION}");
        return Ok(());
    }

    let paths = match &opts.data_dir {
        Some(dir) => XdgPaths::from_root(dir.clone()),
        None => XdgPaths::resolve(None)?,
    };
    let mut store = HostStateStore::open(paths.clone())?;
    let companion_port = opts.companion_port.unwrap_or(store.data().companion_port);
    let sunshine = HostController::new(
        paths.sunshine_conf_file(),
        paths.data_dir.join("engine-auth"),
    );

    let cmd_slices: Vec<&str> = cmd.iter().map(String::as_str).collect();
    match cmd_slices.as_slice() {
        ["run"] => {
            if store.data().has_any_password() && !store.data().invite.enabled {
                let _ = InviteManager::enable(&mut store);
            }
            let session_mode = read_session_mode(&paths.config_dir);
            let _ = ensure_default_apps_file(&paths.sunshine_dir);
            let http_port = store.data().configured_http_port();
            let host_name = format!("PiuLink Linux {}", current_hostname());
            let stream_child = if let Some(bin) = resolve_stream_host_binary() {
                let child = spawn_stream_host(
                    &bin,
                    &paths,
                    http_port,
                    &host_name,
                    &session_mode,
                )?;
                Some(ManagedStreamHost {
                    bin,
                    paths: paths.clone(),
                    http_port,
                    host_name,
                    session_mode,
                    child,
                    started_at: Instant::now(),
                    startup_retries: 0,
                })
            } else {
                eprintln!(
                    "warning: piulink-stream-host binary not found; starting Companion server only."
                );
                None
            };
            serve_loop(&opts, &paths, &store, companion_port, stream_child)?;
        }
        ["serve"] => {
            serve_loop(&opts, &paths, &store, companion_port, None)?;
        }
        ["setup"] => {
            let mode = read_session_mode(&paths.config_dir);
            let apps_path = ensure_default_apps_file(&paths.sunshine_dir)?;
            let payload = serde_json::json!({
                "sessionMode": mode,
                "appsPath": apps_path,
                "dataDir": paths.data_dir,
            });
            if opts.json {
                print_value(&payload)?;
            } else {
                println!("PiuLink Linux session mode: {mode}");
            }
        }
        ["setup", mode] => {
            let saved = write_session_mode(&paths.config_dir, mode)?;
            let apps_path = ensure_default_apps_file(&paths.sunshine_dir)?;
            let _ = sunshine.persist_port(store.data().custom_port);
            let payload = serde_json::json!({
                "sessionMode": saved,
                "appsPath": apps_path,
                "dataDir": paths.data_dir,
            });
            if opts.json {
                print_value(&payload)?;
            } else {
                println!("PiuLink Linux session mode set to: {saved}");
            }
        }
        ["status"] => {
            let payload = build_status_json(&paths, &store, companion_port);
            if opts.json {
                print_value(&payload)?;
            } else {
                let invite_enabled = payload["invite"]["enabled"].as_bool().unwrap_or(false);
                println!("PiuLink Linux Host {VERSION}");
                println!(
                    "  Mode        : {}",
                    payload["sessionMode"].as_str().unwrap_or("desktop")
                );
                println!(
                    "  Fingerprint : {}",
                    payload["fingerprint"].as_str().unwrap_or("")
                );
                println!(
                    "  Remote Code : {}",
                    payload["remoteCodeFormatted"].as_str().unwrap_or("")
                );
                if let Some(tp) = payload["tempPassword"].as_str() {
                    println!("  Temp Pass   : {tp}");
                }
                println!(
                    "  HTTP Port   : {} (companion {})",
                    store.data().configured_http_port(),
                    companion_port
                );
                println!(
                    "  Invite      : {}",
                    if invite_enabled { "enabled" } else { "disabled" }
                );
                println!(
                    "  Displays    : {}",
                    payload["displayCount"].as_u64().unwrap_or(0)
                );
                println!("  Data Dir    : {}", paths.data_dir.display());
            }
        }
        ["doctor"] => {
            let report = build_doctor_json(&paths, &store, &sunshine, companion_port);
            print_value(&report)?;
        }
        ["mcp"] => {
            let ctx = mcp::McpContext {
                paths: &paths,
                store: &store,
                sunshine: &sunshine,
                companion_port,
            };
            mcp::run_mcp_stdio(&ctx)?;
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
        ["capture-output"] => {
            let displays = detect_displays_or_fallback();
            let primary = displays
                .iter()
                .find(|d| d.is_primary)
                .or_else(|| displays.first())
                .ok_or_else(|| anyhow::anyhow!("No active display output detected."))?;
            println!("{}", primary.capture_output);
        }
        ["capture-index"] => {
            let displays = detect_displays_or_fallback();
            let primary = displays
                .iter()
                .find(|d| d.is_primary)
                .or_else(|| displays.first())
                .ok_or_else(|| anyhow::anyhow!("No active display output detected."))?;
            println!("{}", primary.capture_index);
        }
        ["apps"] => {
            let catalog = load_or_default_apps(&paths.sunshine_dir);
            if opts.json {
                print_value(&catalog)?;
            } else {
                for app in &catalog.apps {
                    match &app.cmd {
                        Some(c) => println!("{} ({})", app.name, c),
                        None => println!("{}", app.name),
                    }
                }
            }
        }
        ["peers"] | ["clients"] => {
            let devices = &store.data().devices;
            if opts.json {
                print_value(devices)?;
            } else if devices.is_empty() {
                println!("No paired devices.");
            } else {
                for dev in devices {
                    println!(
                        "{}  trusted={}  fp={}  transferReady={}",
                        dev.name,
                        dev.trusted,
                        dev.fingerprint,
                        dev.transfer_token.is_some()
                    );
                }
            }
        }
        ["peers", "trust", fp] | ["clients", "trust", fp] => {
            let updated = store.set_device_trusted(fp, true)?;
            if !updated {
                bail!("Paired device with fingerprint '{fp}' not found.");
            }
            if opts.json {
                print_value(&serde_json::json!({ "fingerprint": fp, "trusted": true }))?;
            } else {
                println!("Device {fp} marked as trusted.");
            }
        }
        ["peers", "untrust", fp] | ["clients", "untrust", fp] => {
            let updated = store.set_device_trusted(fp, false)?;
            if !updated {
                bail!("Paired device with fingerprint '{fp}' not found.");
            }
            let disconnected = notify_running_host_disconnect(&paths, companion_port, Some(fp));
            if opts.json {
                print_value(&serde_json::json!({
                    "fingerprint": fp,
                    "trusted": false,
                    "disconnected": disconnected,
                }))?;
            } else {
                println!("Device {fp} trust revoked (disconnected={disconnected}).");
            }
        }
        ["peers", "remove", fp] | ["clients", "remove", fp] => {
            let removed = store.remove_device(fp)?;
            if !removed {
                bail!("Paired device with fingerprint '{fp}' not found.");
            }
            let disconnected = notify_running_host_disconnect(&paths, companion_port, Some(fp));
            if opts.json {
                print_value(&serde_json::json!({
                    "fingerprint": fp,
                    "removed": true,
                    "disconnected": disconnected,
                }))?;
            } else {
                println!("Device {fp} removed (disconnected={disconnected}).");
            }
        }
        ["approval", "pending"] => {
            let token = read_local_approval_token(&paths)?;
            let url = format!("http://127.0.0.1:{companion_port}/v1/approvals/pending");
            let mut resp = ureq::get(&url)
                .header("X-PiuLink-Local-Token", &token)
                .call()
                .with_context(|| format!("query pending approvals at {url}"))?;
            let val: serde_json::Value = resp.body_mut().read_json()?;
            print_value(&val)?;
        }
        ["approval", decision @ ("allow" | "allowOnce" | "deny"), id] => {
            let token = read_local_approval_token(&paths)?;
            let wire_dec = if *decision == "deny" {
                "deny"
            } else {
                "allowOnce"
            };
            let url = format!("http://127.0.0.1:{companion_port}/v1/approvals/decide");
            let mut resp = ureq::post(&url)
                .header("X-PiuLink-Local-Token", &token)
                .send_json(serde_json::json!({ "id": id, "decision": wire_dec }))
                .with_context(|| format!("send approval decision to {url}"))?;
            let val: serde_json::Value = resp.body_mut().read_json()?;
            print_value(&val)?;
        }
        ["access-password"] | ["access-password", "status"] => {
            let configured = store.data().access_password_sha256.is_some();
            if opts.json {
                print_value(&serde_json::json!({ "configured": configured }))?;
            } else {
                println!(
                    "Access password: {}",
                    if configured { "configured" } else { "not set" }
                );
            }
        }
        ["access-password", "set", "--stdin"] => {
            use std::io::Read;
            let mut buf = String::new();
            std::io::stdin()
                .read_to_string(&mut buf)
                .context("read access password from stdin")?;
            let pw = buf.trim_end_matches(&['\r', '\n'][..]);
            apply_access_password(&mut store, &paths, companion_port, opts.json, pw)?;
        }
        ["access-password", "set"] => {
            let pw = std::env::var("PIULINK_ACCESS_PASSWORD").map_err(|_| {
                anyhow::anyhow!(
                    "Missing access password. Pass via PIULINK_ACCESS_PASSWORD env var, --stdin, or as an argument."
                )
            })?;
            apply_access_password(&mut store, &paths, companion_port, opts.json, &pw)?;
        }
        ["access-password", "set", pw] => {
            apply_access_password(&mut store, &paths, companion_port, opts.json, pw)?;
        }
        ["password", "rotate-temp"] | ["access-password", "rotate-temp"] => {
            let next = store.rotate_temp_password()?;
            let code = derive_remote_code(store.host_id());
            if opts.json {
                print_value(&serde_json::json!({
                    "tempPassword": next,
                    "remoteCode": code,
                    "remoteCodeFormatted": format_remote_code(&code),
                }))?;
            } else {
                println!("Temporary password rotated: {next}");
            }
        }
        ["password", "set-temp", "--stdin"] | ["access-password", "set-temp", "--stdin"] => {
            use std::io::Read;
            let mut buf = String::new();
            std::io::stdin()
                .read_to_string(&mut buf)
                .context("read temporary password from stdin")?;
            let pw = buf.trim_end_matches(&['\r', '\n'][..]);
            let next = store.set_temp_password(pw)?;
            let code = derive_remote_code(store.host_id());
            if opts.json {
                print_value(&serde_json::json!({
                    "tempPassword": next,
                    "remoteCode": code,
                    "remoteCodeFormatted": format_remote_code(&code),
                }))?;
            } else {
                println!("Temporary password updated: {next}");
            }
        }
        ["password", "set-temp", pw] | ["access-password", "set-temp", pw] => {
            let next = store.set_temp_password(pw)?;
            let code = derive_remote_code(store.host_id());
            if opts.json {
                print_value(&serde_json::json!({
                    "tempPassword": next,
                    "remoteCode": code,
                    "remoteCodeFormatted": format_remote_code(&code),
                }))?;
            } else {
                println!("Temporary password updated: {next}");
            }
        }
        ["password", "set-temp-rotation", mode_raw]
        | ["access-password", "set-temp-rotation", mode_raw] => {
            let mode = piulink_linux_host::host_state::TempPasswordRotationMode::parse(mode_raw)
                .ok_or_else(|| anyhow::anyhow!("无效的临时密码切换策略: {mode_raw}"))?;
            store.set_temp_password_rotation(mode, None)?;
            if opts.json {
                print_value(&serde_json::json!({
                    "tempPasswordRotationMode": store.data().temp_password_rotation_mode.as_str(),
                    "tempPasswordRotationMinutes": store.data().temp_password_rotation_minutes.clamp(1, 1440),
                }))?;
            } else {
                println!("Temporary password rotation updated: {}", mode.as_str());
            }
        }
        ["password", "set-temp-rotation", mode_raw, mins_raw]
        | ["access-password", "set-temp-rotation", mode_raw, mins_raw] => {
            let mode = piulink_linux_host::host_state::TempPasswordRotationMode::parse(mode_raw)
                .ok_or_else(|| anyhow::anyhow!("无效的临时密码切换策略: {mode_raw}"))?;
            let mins: u32 = mins_raw
                .parse()
                .map_err(|_| anyhow::anyhow!("无效的分钟数: {mins_raw}"))?;
            store.set_temp_password_rotation(mode, Some(mins))?;
            if opts.json {
                print_value(&serde_json::json!({
                    "tempPasswordRotationMode": store.data().temp_password_rotation_mode.as_str(),
                    "tempPasswordRotationMinutes": store.data().temp_password_rotation_minutes.clamp(1, 1440),
                }))?;
            } else {
                println!(
                    "Temporary password rotation updated: {} ({mins}m)",
                    mode.as_str()
                );
            }
        }
        ["access-password", "clear"] => {
            store.set_access_password_hash(None)?;
            let disconnected = notify_running_host_disconnect(&paths, companion_port, None);
            if opts.json {
                print_value(&serde_json::json!({
                    "configured": false,
                    "disconnected": disconnected,
                }))?;
            } else {
                println!("Host access password cleared (disconnected={disconnected}).");
            }
        }
        ["port"] => {
            let report = build_port_json(&store);
            if opts.json {
                print_value(&report)?;
            } else {
                let data = store.data();
                println!(
                    "HTTP Port: {} (default {}, admin {}, companion {})",
                    data.configured_http_port(),
                    DEFAULT_HTTP_PORT,
                    data.derived_ports().admin,
                    companion_port
                );
            }
        }
        ["set-port", "default"] | ["port", "default"] => {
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
        ["set-port", raw_port] | ["port", raw_port] => {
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
        ["invite", "disable"] | ["invite-off"] => {
            InviteManager::disable(&mut store)?;
            if opts.json {
                print_value(&serde_json::json!({ "enabled": false }))?;
            } else {
                println!("Invite disabled. Previous invitation expires within 90 seconds.");
            }
        }
        ["invite", "service"] | ["invite-service"] => {
            let service_urls = store.data().invite.effective_service_urls();
            let service_url = service_urls
                .first()
                .cloned()
                .unwrap_or_else(|| store.data().invite.service_url.clone());
            if opts.json {
                print_value(&serde_json::json!({
                    "serviceUrl": service_url,
                    "serviceUrls": service_urls,
                }))?;
            } else {
                println!("{}", service_urls.join("\n"));
            }
        }
        ["invite", "service", url] | ["invite-service", url] => {
            let normalized = InviteManager::set_services(&mut store, url)?;
            let primary = normalized.first().cloned().unwrap_or_default();
            if opts.json {
                print_value(&serde_json::json!({
                    "serviceUrl": primary,
                    "serviceUrls": normalized,
                }))?;
            } else {
                println!("{}", normalized.join("\n"));
            }
        }
        ["invite", "public-direct"] | ["public-direct"] => {
            print_value(&serde_json::json!({
                "allowPublicDirect": store.data().allow_public_direct
            }))?;
        }
        ["invite", "public-direct", flag @ ("on" | "off" | "true" | "false")]
        | ["public-direct", flag @ ("on" | "off" | "true" | "false")] => {
            let enabled = matches!(*flag, "on" | "true");
            store.set_allow_public_direct(enabled)?;
            if !enabled {
                let _ = InviteManager::disable(&mut store);
            }
            print_value(&serde_json::json!({
                "allowPublicDirect": store.data().allow_public_direct
            }))?;
        }
        ["headless-size"] => {
            let file = paths.config_dir.join("headless-size");
            let current = std::fs::read_to_string(&file)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "1920x1080".to_string());
            if opts.json {
                print_value(&serde_json::json!({ "headlessSize": current }))?;
            } else {
                println!("{current}");
            }
        }
        ["headless-size", value] => {
            let (w, h) = validate_headless_size(value)?;
            let normalized = format!("{w}x{h}");
            write_atomic_private(
                &paths.config_dir.join("headless-size"),
                format!("{normalized}\n").as_bytes(),
            )?;
            if opts.json {
                print_value(&serde_json::json!({ "headlessSize": normalized }))?;
            } else {
                println!("headless-size will use {normalized} on the next Host start.");
            }
        }
        ["gamepad"] => {
            let file = paths.config_dir.join("gamepad");
            let current = std::fs::read_to_string(&file)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "auto".to_string());
            if opts.json {
                print_value(&serde_json::json!({ "gamepad": current }))?;
            } else {
                println!("{current}");
            }
        }
        ["gamepad", value] => {
            let normalized = validate_gamepad_mode(value)?;
            write_atomic_private(
                &paths.config_dir.join("gamepad"),
                format!("{normalized}\n").as_bytes(),
            )?;
            if opts.json {
                print_value(&serde_json::json!({ "gamepad": normalized }))?;
            } else {
                println!("gamepad will use {normalized} on the next Host start.");
            }
        }
        ["microphone"] => {
            let file = paths.config_dir.join("microphone");
            let current = std::fs::read_to_string(&file)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "off".to_string());
            if opts.json {
                print_value(&serde_json::json!({ "microphone": current }))?;
            } else {
                println!("{current}");
            }
        }
        ["microphone", value] => {
            let normalized = validate_on_off(value)?;
            write_atomic_private(
                &paths.config_dir.join("microphone"),
                format!("{normalized}\n").as_bytes(),
            )?;
            if opts.json {
                print_value(&serde_json::json!({ "microphone": normalized }))?;
            } else {
                println!("microphone will use {normalized} on the next Host start.");
            }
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
        ["ssh", "pending"] | ["ssh-pending"] => {
            let auth_path = match opts.authorized_keys {
                Some(p) => p,
                None => SshApprovalManager::default_authorized_keys_path()?,
            };
            let mgr = SshApprovalManager::new(paths.ssh_pending_file(), auth_path);
            print_value(&mgr.pending())?;
        }
        ["ssh", "approve", id, fp] | ["ssh-approve", id, fp] => {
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
            let payload = build_mic_status_json(&paths)?;
            print_value(&payload)?;
        }
        ["unlock"] | ["unlock", "plan"] => {
            let payload = build_unlock_plan_json(None)?;
            print_value(&payload)?;
        }
        ["unlock", "plan", session] => {
            let payload = build_unlock_plan_json(Some(session))?;
            print_value(&payload)?;
        }
        ["install-user"] => {
            handle_install_user(opts.bin_dir.as_deref(), opts.json)?;
        }
        ["virtual-display"] | ["virtual-display", "status"] => {
            let status = virtual_display_status();
            if opts.json {
                print_value(&status)?;
            } else {
                println!("{}", status.message);
            }
        }
        ["virtual-display", "create"] => {
            let status = create_virtual_display(1920, 1080, 60)?;
            if opts.json {
                print_value(&status)?;
            } else {
                println!("{}", status.message);
            }
        }
        ["virtual-display", "create", spec] => {
            let (res_part, fps_part) = spec
                .split_once('@')
                .map(|(r, f)| (r, Some(f)))
                .unwrap_or((spec, None));
            let (w_s, h_s) = res_part
                .split_once('x')
                .or_else(|| res_part.split_once('X'))
                .ok_or_else(|| anyhow::anyhow!("无效的分辨率格式 '{spec}'，示例：1920x1080@60"))?;
            let width: u32 = w_s.trim().parse().context("解析宽度失败")?;
            let height: u32 = h_s.trim().parse().context("解析高度失败")?;
            let fps: u32 = fps_part
                .map(|f| f.trim().parse::<u32>())
                .transpose()
                .context("解析刷新率失败")?
                .unwrap_or(60);
            let status = create_virtual_display(width, height, fps)?;
            if opts.json {
                print_value(&status)?;
            } else {
                println!("{}", status.message);
            }
        }
        ["virtual-display", "remove"] => {
            let status = remove_virtual_display()?;
            if opts.json {
                print_value(&status)?;
            } else {
                println!("{}", status.message);
            }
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
