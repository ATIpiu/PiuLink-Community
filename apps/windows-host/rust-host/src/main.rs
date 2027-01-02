//! Pure-Rust `PiuLink.Host.exe` daemon & MSI/CLI action handler.
#![cfg_attr(not(test), windows_subsystem = "windows")]

#[cfg(windows)]
mod approval_dialog;
#[cfg(windows)]
mod cli;
#[cfg(windows)]
mod mcp;
mod terminal;

use anyhow::{bail, Result};
use piulink_host_core::access_authority::DeviceAccessAuthority;
use piulink_host_core::companion::{CompanionContext, DisplayCompanionServer};
use piulink_host_core::config::{HostConfig, COMPANION_PORT, FILE_TRANSFER_PORT};
use piulink_host_core::direct_invite::DirectInviteRunner;
use piulink_host_core::file_transfer::{
    send_file_to_paired_peers, send_text_to_paired_peers, FileTransferManager, FileTransferTlsServer,
};
use piulink_host_core::invite_bridge::PreloginInviteBridge;
use piulink_host_core::local_access::{
    autostart_command_line, clear_legacy_windows_autostart, query_windows_autostart_raw,
    set_windows_autostart, HostRuntimeState, LocalAccessClient, LocalAccessServer, WireRequest,
    AUTOSTART_VALUE_NAME, DEFAULT_PIPE_NAME,
};
use piulink_host_core::recovery::DisplayRecoveryJournal;
use piulink_host_core::service_control::{
    ensure_failure_recovery, guardian_check, set_service_start_type, start_service, stop_service,
    RUST_STREAM_SERVICE_NAME,
};
use piulink_host_core::shared_text;
use piulink_host_core::ssh::{default_authorized_keys_path, default_sshd_config_path, SshManager};
use piulink_host_core::tls_identity::HostTlsIdentity;
use piulink_host_core::virtual_devices::VirtualDeviceManager;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, Once};
use uuid::Uuid;

const MAX_RUNTIME_LOG_BYTES: u64 = 64 * 1024;
static RUNTIME_PANIC_HOOK_ONCE: Once = Once::new();

fn append_runtime_diag_log(root_dir: &Path, message: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(root_dir);
    let path = root_dir.join("host-runtime.log");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > MAX_RUNTIME_LOG_BYTES {
            let rotated = root_dir.join("host-runtime.log.1");
            let _ = std::fs::remove_file(&rotated);
            let _ = std::fs::rename(&path, &rotated);
        }
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "[{ts}] pid={} {message}", std::process::id());
    }
}

fn install_runtime_panic_hook(root_dir: PathBuf) {
    RUNTIME_PANIC_HOOK_ONCE.call_once(move || {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "<unknown>".to_string());
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                *s
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.as_str()
            } else {
                "<non-string panic payload>"
            };
            let thread_name = std::thread::current()
                .name()
                .unwrap_or("unnamed")
                .to_string();
            let line = format!("PANIC thread={thread_name} location={loc} payload={payload}");
            append_runtime_diag_log(&root_dir, &line);
            let journal = DisplayRecoveryJournal::new(root_dir.join("display-recovery.json"));
            journal.append_diag_line(&line);
            prev(info);
        }));
    });
}

#[derive(Debug, Default)]
struct HostArgs {
    pipe_name: Option<String>,
    data_dir: Option<PathBuf>,
    companion_port: Option<u16>,
    bind_ip: Option<std::net::IpAddr>,
    loopback: bool,
    silent: bool,
    prelogin_bridge: bool,
    exit: bool,
    status: bool,
    repair_desktop: bool,
    msi_action: Option<String>,
    audio_action: Option<String>,
    send_files: Vec<PathBuf>,
    send_shared_text: Option<String>,
    service_action: Option<String>,
    help: bool,
}

fn parse_args(args: &[String]) -> Result<HostArgs> {
    let mut parsed = HostArgs::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => parsed.help = true,
            "--loopback" => parsed.loopback = true,
            "--silent" | "--sign-in" => parsed.silent = true,
            "--prelogin-bridge" => {
                parsed.prelogin_bridge = true;
                parsed.silent = true;
            }
            "--exit" => parsed.exit = true,
            "--status" => parsed.status = true,
            "--repair-desktop" => parsed.repair_desktop = true,
            "--pipe-name" => {
                i += 1;
                let Some(val) = args.get(i) else {
                    bail!("--pipe-name requires a value");
                };
                parsed.pipe_name = Some(val.clone());
            }
            "--data-dir" => {
                i += 1;
                let Some(val) = args.get(i) else {
                    bail!("--data-dir requires a value");
                };
                parsed.data_dir = Some(PathBuf::from(val));
            }
            "--companion-port" => {
                i += 1;
                let Some(val) = args.get(i) else {
                    bail!("--companion-port requires a value");
                };
                parsed.companion_port = Some(val.parse()?);
            }
            "--bind" => {
                i += 1;
                let Some(val) = args.get(i) else {
                    bail!("--bind requires an IP address");
                };
                parsed.bind_ip = Some(val.parse()?);
            }
            flag @ ("--msi-install-display"
            | "--msi-rollback-display"
            | "--msi-commit-display"
            | "--msi-install-microphone"
            | "--msi-rollback-microphone"
            | "--msi-commit-microphone"
            | "--msi-install-speaker"
            | "--msi-rollback-speaker"
            | "--msi-commit-speaker") => {
                parsed.msi_action = Some(flag.to_string());
                if let Some(next) = args.get(i + 1) {
                    if !next.starts_with("--") {
                        i += 1;
                    }
                }
            }
            flag @ ("--save-setup-audio" | "--restore-setup-audio") => {
                parsed.audio_action = Some(flag.to_string());
            }
            flag @ ("--service-status" | "--service-start" | "--service-stop") => {
                parsed.service_action = Some(flag.to_string());
            }
            "--send" => {
                i += 1;
                while let Some(next) = args.get(i) {
                    if next.starts_with("--") {
                        i -= 1;
                        break;
                    }
                    parsed.send_files.push(PathBuf::from(next));
                    i += 1;
                }
            }
            "--send-shared-text" => {
                i += 1;
                let Some(val) = args.get(i) else {
                    bail!("--send-shared-text requires a UUID argument");
                };
                parsed.send_shared_text = Some(val.clone());
            }
            other => bail!("Unknown argument: {other}"),
        }
        i += 1;
    }
    Ok(parsed)
}

fn print_help() {
    println!(
        "PiuLink.Host (Pure Rust)\n\
         \n\
         Usage:\n\
           PiuLink.Host.exe [--silent] [--pipe-name <name>] [--companion-port <port>]\n\
           PiuLink.Host.exe --exit [--pipe-name <name>]\n\
           PiuLink.Host.exe --status [--pipe-name <name>]\n\
           PiuLink.Host.exe --repair-desktop\n\
           PiuLink.Host.exe --msi-{{install|rollback|commit}}-{{display|microphone|speaker}}\n\
           PiuLink.Host.exe --{{save|restore}}-setup-audio\n\
           PiuLink.Host.exe --send <file...>\n\
           PiuLink.Host.exe --send-shared-text <uuid>"
    );
}

const EXIT_ALREADY_RUNNING: u8 = 2;

#[derive(Debug)]
struct AlreadyRunningError(String);

impl std::fmt::Display for AlreadyRunningError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AlreadyRunningError {}

#[cfg(windows)]
struct SingleInstanceGuard {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl SingleInstanceGuard {
    fn acquire(pipe_name: &str) -> Result<Self> {
        use std::ptr::null_mut;
        use windows_sys::Win32::Foundation::{
            CloseHandle, GetLastError, LocalFree, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS,
            HLOCAL,
        };
        use windows_sys::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
        use windows_sys::Win32::System::Threading::{CreateMutexW, OpenMutexW};

        const SYNCHRONIZE: u32 = 0x0010_0000;

        let sanitized: String = pipe_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();

        // Use Global\ namespace with restricted DACL so Session 0 service and interactive
        // desktop sessions enforce cross-session mutual exclusion, falling back to Local\
        // only when SeCreateGlobalPrivilege is absent and no Global mutex exists.
        let global_name = format!("Global\\PiuLink.Host.Instance.{sanitized}");
        let global_w: Vec<u16> = global_name.encode_utf16().chain(Some(0)).collect();
        let sddl_w: Vec<u16> = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;IU)"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        let sd_ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl_w.as_ptr(),
                SDDL_REVISION_1 as u32,
                &mut sd,
                null_mut(),
            )
        } != 0;
        struct SdGuard(PSECURITY_DESCRIPTOR);
        impl Drop for SdGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { LocalFree(self.0 as HLOCAL) };
                }
            }
        }
        let _sd_guard = SdGuard(sd);
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: if sd_ok { sd } else { null_mut() },
            bInheritHandle: 0,
        };

        let mut active_name = global_name.clone();
        let mut handle = unsafe {
            CreateMutexW(
                if sd_ok { &mut sa } else { std::ptr::null() },
                1,
                global_w.as_ptr(),
            )
        };
        if handle.is_null() && unsafe { GetLastError() } == ERROR_ACCESS_DENIED {
            let existing = unsafe { OpenMutexW(SYNCHRONIZE, 0, global_w.as_ptr()) };
            if !existing.is_null() {
                unsafe { CloseHandle(existing) };
                let msg = format!(
                    "Another PiuLink.Host instance is already running for pipe '{pipe_name}' (mutex='{global_name}', current_pid={}).",
                    std::process::id()
                );
                return Err(anyhow::Error::new(AlreadyRunningError(msg)));
            }
            active_name = format!("Local\\PiuLink.Host.Instance.{sanitized}");
            let local_w: Vec<u16> = active_name.encode_utf16().chain(Some(0)).collect();
            handle = unsafe { CreateMutexW(std::ptr::null(), 1, local_w.as_ptr()) };
        }

        if handle.is_null() {
            bail!("Failed to create single-instance mutex '{active_name}'.");
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(handle) };
            let msg = format!(
                "Another PiuLink.Host instance is already running for pipe '{pipe_name}' (mutex='{active_name}', current_pid={}). If this happened after an upgrade, check for a leftover PiuLink.Host.exe process holding the lock or run 'PiuLink.Host.exe --exit'.",
                std::process::id()
            );
            return Err(anyhow::Error::new(AlreadyRunningError(msg)));
        }
        Ok(Self { handle })
    }
}

#[cfg(windows)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.handle) };
        }
    }
}

fn run() -> Result<()> {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let args = parse_args(&raw_args)?;
    #[cfg(windows)]
    if args.help
        || args.exit
        || args.status
        || args.repair_desktop
        || args.msi_action.is_some()
        || args.audio_action.is_some()
        || args.service_action.is_some()
        || !args.send_files.is_empty()
        || args.send_shared_text.is_some()
    {
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(
                windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
    }
    if args.help {
        print_help();
        return Ok(());
    }

    let pipe_name = args
        .pipe_name
        .as_deref()
        .unwrap_or(DEFAULT_PIPE_NAME);

    if args.exit {
        #[cfg(windows)]
        {
            let reply = LocalAccessClient::send(pipe_name, &WireRequest::simple("exit"), 5000)?;
            if let Some(err) = reply.error {
                bail!("Host rejected --exit: {err}");
            }
            println!("PiuLink.Host shutdown acknowledged ({pipe_name}).");
            return Ok(());
        }
        #[cfg(not(windows))]
        {
            bail!("--exit requires Windows named pipes.");
        }
    }

    if args.status {
        #[cfg(windows)]
        {
            let reply = LocalAccessClient::send(pipe_name, &WireRequest::simple("status"), 3000)?;
            println!("{}", serde_json::to_string_pretty(&reply)?);
            return Ok(());
        }
        #[cfg(not(windows))]
        {
            bail!("--status requires Windows named pipes.");
        }
    }

    let config = match &args.data_dir {
        Some(dir) => HostConfig::new(dir.clone()),
        None => HostConfig::default(),
    };
    let real_host_mode = args.data_dir.is_none();
    let mut driver_dirs = vec![config.root_dir.join("drivers")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            driver_dirs.push(dir.join("drivers"));
        }
    }
    let vdev_mgr = VirtualDeviceManager::new(
        config.root_dir.join("virtual-devices-state.json"),
        driver_dirs,
    );

    if args.repair_desktop {
        let journal = DisplayRecoveryJournal::new(config.root_dir.join("display-recovery.json"));
        let report = journal.repair_desktop()?;
        println!("{}", report.message);
        if !report.succeeded {
            bail!("{}", report.message);
        }
        return Ok(());
    }

    if let Some(action) = args.msi_action {
        let state = vdev_mgr.dispatch_flag_with_os(&action, real_host_mode)?;
        println!(
            "MSI custom action completed: {action} (display={:?}, mic={:?}, speaker={:?})",
            state.display_phase, state.microphone_phase, state.speaker_phase
        );
        return Ok(());
    }

    if let Some(svc_action) = args.service_action {
        match svc_action.as_str() {
            "--service-status" => {
                println!("{}", serde_json::to_string_pretty(&guardian_check())?);
            }
            "--service-start" => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&start_service(RUST_STREAM_SERVICE_NAME)?)?
                );
            }
            "--service-stop" => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&stop_service(RUST_STREAM_SERVICE_NAME)?)?
                );
            }
            _ => {}
        }
        return Ok(());
    }

    if let Some(action) = args.audio_action {
        let state = vdev_mgr.dispatch_flag_with_os(&action, real_host_mode)?;
        println!(
            "Setup audio action completed: {action} (snapshot={})",
            state.saved_audio_snapshot.is_some()
        );
        return Ok(());
    }

    if !args.send_files.is_empty() {
        for path in &args.send_files {
            if !path.exists() {
                bail!("File not found: {}", path.display());
            }
        }
        #[cfg(windows)]
        if real_host_mode || args.pipe_name.is_some() {
            let file_strs: Vec<String> = args
                .send_files
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect();
            let req = WireRequest {
                version: 1,
                command: "sendFiles".to_string(),
                send_files: Some(file_strs),
                ..Default::default()
            };
            if let Ok(reply) = LocalAccessClient::send(pipe_name, &req, 10_000) {
                if let Some(err) = reply.error {
                    bail!("Host rejected --send: {err}");
                }
                if let Some(msg) = reply.action_message {
                    println!("{msg}");
                }
                return Ok(());
            }
        }
        let ft = FileTransferManager::new(
            config.root_dir.join("file-transfer.json"),
            config.root_dir.join("staging"),
        );
        for path in &args.send_files {
            let (sent, errors) = send_file_to_paired_peers(&ft, &config.root_dir, path);
            if !errors.is_empty() {
                eprintln!("{} transfer(s) failed. Check the receiver and reconnect the P2P session.", errors.len());
            }
            if sent > 0 {
                println!("Sent file to {sent} paired peer(s): {}", path.display());
            } else {
                let staged = ft.stage_file(path)?;
                println!("Queued file for transfer: {} ({} bytes)", staged.name, staged.size_bytes);
            }
        }
        return Ok(());
    }

    if let Some(id_str) = args.send_shared_text {
        let id = Uuid::parse_str(&id_str)?;
        let path = shared_text::path_for(id);
        let text = shared_text::read_shared_text(id)?;
        #[cfg(windows)]
        if real_host_mode || args.pipe_name.is_some() {
            let req = WireRequest {
                version: 1,
                command: "sendSharedText".to_string(),
                shared_text_id: Some(id_str.clone()),
                ..Default::default()
            };
            if let Ok(reply) = LocalAccessClient::send(pipe_name, &req, 10_000) {
                if let Some(err) = reply.error {
                    bail!("Host rejected --send-shared-text: {err}");
                }
                if let Some(msg) = reply.action_message {
                    println!("{msg}");
                }
                return Ok(());
            }
        }
        let ft = FileTransferManager::new(
            config.root_dir.join("file-transfer.json"),
            config.root_dir.join("staging"),
        );
        let file_name = format!("piulink-shared-text-{}.txt", id.simple());
        let (sent, errors) = send_text_to_paired_peers(&ft, &config.root_dir, &file_name, &text);
        if !errors.is_empty() {
            eprintln!("{} transfer(s) failed. Check the receiver and reconnect the P2P session.", errors.len());
        }
        if sent > 0 {
            shared_text::delete_shared_text(id);
            println!("Sent shared text ({} bytes) to {sent} paired peer(s).", text.len());
        } else {
            println!(
                "Loaded shared text ({} bytes) from {} (retained until transmitted)",
                text.len(),
                path.display()
            );
        }
        return Ok(());
    }

    if args.prelogin_bridge {
        install_runtime_panic_hook(config.root_dir.clone());
        return run_prelogin_bridge(&config, &args);
    }

    install_runtime_panic_hook(config.root_dir.clone());
    let runtime_log_dir = config.root_dir.clone();

    #[cfg(windows)]
    let _instance_guard = SingleInstanceGuard::acquire(pipe_name)?;
    append_runtime_diag_log(
        &runtime_log_dir,
        &format!("HOST_START pipe={pipe_name} silent={} real_host_mode={real_host_mode}", args.silent),
    );

    let authority_path = config.root_dir.join("device-access.json");
    let mut authority = DeviceAccessAuthority::open(authority_path)?;
    let tls_identity = HostTlsIdentity::load_or_create(&config.root_dir).ok();
    if let Some(id) = &tls_identity {
        let _ = authority.set_host_fingerprint(&id.spki_fingerprint_sha256_upper);
    }
    let host_fingerprint = tls_identity
        .as_ref()
        .map(|id| id.spki_fingerprint_sha256_upper.clone())
        .unwrap_or_else(|| authority.host_fingerprint().to_string());
    let shared_authority = Arc::new(Mutex::new(authority));
    let recovery = DisplayRecoveryJournal::new(config.root_dir.join("display-recovery.json"));
    let ft_mgr = FileTransferManager::new(
        config.root_dir.join("file-transfer.json"),
        config.root_dir.join("staging"),
    );
    let ssh_mgr = SshManager::new(default_authorized_keys_path(), default_sshd_config_path());
    // Android `PairedSocketTls.handshakePinnedHost` pins the TLS server cert's SPKI SHA-256.
    let stop = Arc::new(AtomicBool::new(false));

    // When using a custom --pipe-name for isolated testing, default companion port to 0
    // (ephemeral) so we never collide with an installed Host listening on 48011.
    let companion_port = args.companion_port.unwrap_or_else(|| {
        if args.pipe_name.is_some() {
            0
        } else {
            COMPANION_PORT
        }
    });
    let bind_ip: std::net::IpAddr = if args.loopback {
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
    } else if let Some(explicit) = args.bind_ip.or_else(|| {
        std::env::var("PIULINK_HOST_BIND_IP")
            .ok()
            .and_then(|s| s.trim().parse().ok())
    }) {
        explicit
    } else if args.pipe_name.is_some() {
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
    } else {
        std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)
    };
    let bind_addr: SocketAddr = (bind_ip, companion_port).into();
    let terminal_history_dir = if real_host_mode {
        terminal::default_history_directory()
    } else {
        config.root_dir.join("TerminalHistory")
    };
    let terminal_mgr =
        terminal::RemoteTerminalManager::new(terminal_history_dir, real_host_mode);

    let mut companion_ctx = CompanionContext::new(host_fingerprint.clone())
        .with_host_version(env!("CARGO_PKG_VERSION"))
        .with_identity_dir(config.root_dir.clone())
        .with_authority(shared_authority.clone())
        .with_approval_wait_timeout(std::time::Duration::from_secs(120))
        .with_paired_state_path(config.root_dir.join("state.json"))
        .with_recovery(recovery.clone())
        .with_file_transfer(ft_mgr.clone())
        .with_ssh(ssh_mgr)
        .with_os_clipboard(real_host_mode)
        .with_terminal_handler({
            let mgr = terminal_mgr.clone();
            move |req, stream| terminal::handle_terminal_http(&mgr, req, stream)
        });
    if let Some(id) = &tls_identity {
        companion_ctx = companion_ctx.with_tls_identity(id);
    }
    let companion_ctx_watch = companion_ctx.clone();
    let companion_ctx_exit = companion_ctx.clone();
    let companion = {
        let mut bound = None;
        for attempt in 0..6 {
            match DisplayCompanionServer::start_with_context(bind_addr, companion_ctx.clone()) {
                Ok(server) => {
                    bound = Some(server);
                    break;
                }
                Err(err) if attempt < 5 => {
                    eprintln!(
                        "[piulink-host] companion bind on {bind_addr} failed (attempt {}/6): {err}; retrying...",
                        attempt + 1
                    );
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
                Err(err) => {
                    eprintln!(
                        "[piulink-host] WARN: companion bind on {bind_addr} failed after 6 attempts: {err}; companion server disabled"
                    );
                }
            }
        }
        bound
    };

    let invite_bridge = PreloginInviteBridge::new(config.root_dir.join("prelogin-invite.json"));
    {
        let auth = shared_authority.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(err) = invite_bridge.publish(
            &auth.host_id().to_string(),
            &host_fingerprint,
            auth.invite_link(),
        ) {
            eprintln!("Failed to publish prelogin invite bridge: {err}");
        }
    }

    let ft_port = if args.pipe_name.is_some() {
        0
    } else {
        FILE_TRANSFER_PORT
    };
    let ft_server = match tls_identity.as_ref() {
        Some(id) => {
            let ft_addr: std::net::SocketAddr = (bind_ip, ft_port).into();
            match FileTransferTlsServer::start(ft_addr, ft_mgr, shared_authority.clone(), id) {
                Ok(server) => Some(server),
                Err(err) => {
                    eprintln!(
                        "[piulink-host] WARN: file transfer TLS server bind on {ft_addr} failed: {err}; file transfer disabled"
                    );
                    None
                }
            }
        }
        None => {
            eprintln!(
                "[piulink-host] WARN: TLS identity unavailable; file transfer TLS server disabled"
            );
            None
        }
    };

    let direct_invite_runner = if real_host_mode {
        let direct_exe = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("piulink-direct.exe")))
            .unwrap_or_else(|| PathBuf::from("piulink-direct.exe"));
        Some(DirectInviteRunner::spawn(
            shared_authority.clone(),
            config.root_dir.clone(),
            direct_exe,
        ))
    } else {
        None
    };

    let mut runtime = HostRuntimeState::new_shared(
        config,
        shared_authority.clone(),
        recovery.clone(),
        stop.clone(),
    );
    runtime.companion_listening = companion.is_some();
    runtime.file_transfer_listening = ft_server.is_some();
    runtime.headless = true;
    runtime.invite_bridge = Some(invite_bridge);
    runtime.on_session_revoked = Some(Arc::new({
        let mgr = terminal_mgr.clone();
        let comp_ctx = companion_ctx.clone();
        move |peer_fp| {
            comp_ctx.invalidate_authorized_peers(peer_fp);
            let terminated = mgr.revoke_peer_sessions(peer_fp);
            if terminated > 0 {
                eprintln!(
                    "[piulink-host] Revoked and terminated {terminated} active terminal session(s) (peer={peer_fp:?})."
                );
            }
        }
    }));
    if real_host_mode {
        runtime.ssh = SshManager::new(default_authorized_keys_path(), default_sshd_config_path());
        runtime.virtual_devices = vdev_mgr;
    }
    // Enable real shell launches and HKCU\...\Run startup registration only for non-isolated runs.
    runtime.allow_shell_launch = real_host_mode;
    runtime.allow_registry_autostart = real_host_mode;
    if real_host_mode {
        // Keep P2P direct-connect enabled by default once the host environment is ready.
        if !runtime.preferences.public_enabled {
            runtime.preferences.public_enabled = true;
            if let Err(err) = runtime.config.save_preferences(&runtime.preferences) {
                eprintln!("PiuLink Host: failed to persist default public_enabled=true: {err}");
            }
        }
        // If any host password (permanent or auto-generated temp password) is configured,
        // auto-enable remote invite so the 9-digit remote code, P2P & QR are ready.
        let enabled_invite_now = shared_authority
            .lock()
            .ok()
            .map(|mut auth| {
                if auth.has_any_password() && !auth.invite_enabled() {
                    auth.enable_invite().is_ok()
                } else {
                    false
                }
            })
            .unwrap_or(false);
        if enabled_invite_now {
            runtime.sync_invite_bridge();
        }
        // Always ensure the Windows streaming service is running when PiuLink Host starts.
        if let Err(err) = start_service(RUST_STREAM_SERVICE_NAME) {
            eprintln!("PiuLink Host: failed to auto-start streaming service: {err}");
        }
    }
    if real_host_mode && runtime.preferences.auto_start {
        let startup_cmd = autostart_command_line();
        // Only register or repair the HKCU Run entry when absent or pointing elsewhere,
        // so we don't silently override an explicit Task Manager StartupApproved disable
        // on every background launch (explicitly toggling autoStart in UI clears it).
        let needs_register = match query_windows_autostart_raw(AUTOSTART_VALUE_NAME) {
            Ok(Some(existing)) => !existing.eq_ignore_ascii_case(&startup_cmd),
            _ => true,
        };
        if needs_register {
            if let Err(err) = set_windows_autostart(AUTOSTART_VALUE_NAME, true, &startup_cmd) {
                eprintln!("PiuLink Host: failed to ensure Windows startup entry: {err}");
            }
        }
        clear_legacy_windows_autostart();
        let _ = set_service_start_type(RUST_STREAM_SERVICE_NAME, true);
        let _ = ensure_failure_recovery(RUST_STREAM_SERVICE_NAME);
    }
    let admin_port_for_bg = runtime.config.derived_ports().admin;
    let host_fp_for_bg = shared_authority
        .lock()
        .ok()
        .map(|a| a.host_fingerprint().to_string());
    let vdev_mgr_for_probe = runtime.virtual_devices.clone();
    let ssh_for_probe = runtime.ssh.clone();

    let state = Arc::new(Mutex::new(runtime));

    let mut bg_threads: Vec<std::thread::JoinHandle<()>> = Vec::new();
    if real_host_mode {
        let state_probe = state.clone();
        let host_fp_probe = host_fp_for_bg.clone();
        let stop_probe = stop.clone();
        bg_threads.push(std::thread::spawn(move || {
            let vdev = vdev_mgr_for_probe.probe();
            let mut last_has_phys = piulink_host_core::companion::has_active_physical_display();
            let ssh = ssh_for_probe.probe_status();
            let (mut last_ts_ready, mut last_ts_ip) = HostRuntimeState::probe_tailscale_status();
            let active_streams = piulink_host_core::stream_admin::get_stream_state_on_port(
                admin_port_for_bg,
                host_fp_probe.as_deref(),
            )
            .map(|st| st.active_streams)
            .unwrap_or(0);
            if let Ok(mut rt) = state_probe.lock() {
                rt.cached_vdev = vdev;
                rt.cached_has_physical_display = last_has_phys;
                rt.cached_ssh = ssh;
                rt.cached_tailscale_ready = last_ts_ready;
                rt.cached_tailscale_ip = last_ts_ip.clone();
                rt.active_stream_count = active_streams;
            }

            // Continue re-probing Tailscale & physical display presence with boot-time backoff
            // (5s/15s/30s/60s) and 60s steady-state refresh so co-boot races or display/VPN
            // topology changes automatically update cached status.
            let mut attempt = 0usize;
            while !stop_probe.load(std::sync::atomic::Ordering::Relaxed) {
                let wait = next_tailscale_probe_delay(attempt, last_ts_ready);
                let mut waited = std::time::Duration::ZERO;
                while waited < wait {
                    if stop_probe.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                    let slice = (wait - waited).min(std::time::Duration::from_millis(500));
                    std::thread::sleep(slice);
                    waited += slice;
                }
                if stop_probe.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                let (ts_ready, ts_ip) = HostRuntimeState::probe_tailscale_status();
                let has_phys = piulink_host_core::companion::has_active_physical_display();
                if ts_ready != last_ts_ready || ts_ip != last_ts_ip || has_phys != last_has_phys {
                    last_ts_ready = ts_ready;
                    last_ts_ip = ts_ip.clone();
                    last_has_phys = has_phys;
                    if let Ok(mut rt) = state_probe.lock() {
                        rt.cached_tailscale_ready = ts_ready;
                        rt.cached_tailscale_ip = ts_ip;
                        rt.cached_has_physical_display = has_phys;
                    }
                }
                attempt = attempt.saturating_add(1);
            }
        }));
    }

    let recovery_exit = recovery.clone();
    #[cfg(windows)]
    if real_host_mode {
        let stop_approve = stop.clone();
        let auth_approve = shared_authority.clone();
        bg_threads.push(std::thread::spawn(move || {
            let mut tracker = approval_dialog::ApprovalPromptTracker::new();
            while !stop_approve.load(std::sync::atomic::Ordering::Relaxed) {
                let pending = auth_approve
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .pending_approval();
                if let Some(req) = pending {
                    let now = std::time::Instant::now();
                    if tracker.should_prompt(req.id, now) {
                        let (dev_name, dev_fp) = match req.label.rsplit_once(" (") {
                            Some((name, rest)) => (
                                name.trim().to_string(),
                                rest.trim_end_matches(')').trim().to_string(),
                            ),
                            None => (req.label.clone(), String::new()),
                        };
                        let auth_check = auth_approve.clone();
                        let stop_check = stop_approve.clone();
                        let req_id = req.id;
                        let outcome = approval_dialog::prompt_windows_owner_approval_with_outcome(
                            &dev_name,
                            &dev_fp,
                            move || {
                                if stop_check.load(std::sync::atomic::Ordering::Relaxed) {
                                    return true;
                                }
                                auth_check
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .pending_approval()
                                    .map(|p| p.id)
                                    != Some(req_id)
                            },
                        );
                        tracker.record_outcome(req_id, outcome, std::time::Instant::now());
                        if let approval_dialog::ApprovalPromptOutcome::Decision(decision) = outcome
                        {
                            let mut auth = auth_approve.lock().unwrap_or_else(|e| e.into_inner());
                            match decision {
                                piulink_host_core::companion::ApprovalDecision::Deny => {
                                    let _ = auth.reject_approval(req_id);
                                }
                                piulink_host_core::companion::ApprovalDecision::AllowOnce
                                | piulink_host_core::companion::ApprovalDecision::Trust => {
                                    let _ = auth.approve(req_id);
                                }
                            }
                        }
                    }
                } else {
                    tracker.clear();
                }
                for _ in 0..4 {
                    if stop_approve.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }));
    }
    if real_host_mode {
        let stop_watch = stop.clone();
        let recovery_watch = recovery;
        let state_watch = state.clone();
        let host_fp_watch = host_fp_for_bg.clone();
        bg_threads.push(std::thread::spawn(move || {
            let mut watcher = RecoveryWatcherState::default();

            let poll_streams = || {
                piulink_host_core::stream_admin::get_stream_state_on_port(
                    admin_port_for_bg,
                    host_fp_watch.as_deref(),
                )
            };

            // Do not repair orphaned journals immediately on startup with zero grace polls;
            // seed runtime state and let the watcher loop enforce ORPHAN_IDLE_POLLS grace.
            if recovery_watch.load_pending().is_some() {
                if let Ok(st) = poll_streams() {
                    if let Ok(mut rt) = state_watch.lock() {
                        rt.active_stream_count = st.active_streams;
                    }
                    if st.active_streams > 0 {
                        watcher.saw_active = true;
                    }
                }
            }

            while !stop_watch.load(std::sync::atomic::Ordering::Relaxed) {
                let poll = poll_streams();
                if let Ok(ref st) = poll {
                    if let Ok(mut rt) = state_watch.lock() {
                        rt.active_stream_count = st.active_streams;
                    }
                }
                let has_pending = recovery_watch.load_pending().is_some();
                let has_lease = companion_ctx_watch.has_active_lease();
                if watcher.step(poll.as_ref().ok(), has_lease, has_pending) {
                    let now = std::time::Instant::now();
                    if !watcher.in_backoff(now) {
                        if let Some(_display_guard) =
                            companion_ctx_watch.try_lock_session_displays()
                        {
                            // Final confirmation poll before repairing; defer on any poll error or activity.
                            // Do NOT block on exclusive_display / virtual_extension_active here because
                            // an abrupt client disconnect without lease release can leave those flags stale;
                            // session_displays_lock + has_active_lease + poll_streams() guard active work.
                            let confirmed_idle = !companion_ctx_watch.has_active_lease()
                                && matches!(poll_streams(), Ok(s) if !s.is_busy());
                            if confirmed_idle && recovery_watch.load_pending().is_some() {
                                match recovery_watch.repair_desktop() {
                                    Ok(report) if report.succeeded => {
                                        companion_ctx_watch.clear_stale_display_mode_flags();
                                        let has_phys =
                                            piulink_host_core::companion::has_active_physical_display();
                                        if let Ok(mut rt) = state_watch.lock() {
                                            rt.cached_has_physical_display = has_phys;
                                        }
                                        watcher.record_repair_success();
                                    }
                                    Ok(report) if report.deferred => {
                                        let delay = watcher
                                            .record_repair_failure(std::time::Instant::now());
                                        recovery_watch.append_diag_line(&format!(
                                            "REPAIR_DEFERRED reason=physical_monitor_absent backoff_secs={} message={}",
                                            delay.as_secs(),
                                            report.message
                                        ));
                                    }
                                    Ok(report) => {
                                        let delay = watcher
                                            .record_repair_failure(std::time::Instant::now());
                                        recovery_watch.append_diag_line(&format!(
                                            "REPAIR_FAILED backoff_secs={} message={}",
                                            delay.as_secs(),
                                            report.message
                                        ));
                                        eprintln!(
                                            "[piulink-host] watcher display repair failed (retry in {}s): {}",
                                            delay.as_secs(),
                                            report.message
                                        );
                                    }
                                    Err(err) => {
                                        let delay = watcher
                                            .record_repair_failure(std::time::Instant::now());
                                        recovery_watch.append_diag_line(&format!(
                                            "WATCHER_REPAIR_ERROR backoff_secs={} error={err}",
                                            delay.as_secs()
                                        ));
                                        eprintln!(
                                            "[piulink-host] watcher display repair failed (retry in {}s): {err}",
                                            delay.as_secs()
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                for _ in 0..30 {
                    if stop_watch.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }));
    }

    if !args.silent {
        println!("PiuLink.Host (pure Rust) listening on pipe: {pipe_name}");
        if let Some(comp) = &companion {
            println!("DisplayCompanionServer listening on {}", comp.local_addr());
        }
    }

    #[cfg(windows)]
    let serve_result = {
        let server = LocalAccessServer::new(pipe_name, state);
        server.serve_blocking()
    };
    #[cfg(not(windows))]
    let serve_result: Result<()> = Ok(());

    stop.store(true, std::sync::atomic::Ordering::Release);
    for handle in bg_threads {
        let _ = handle.join();
    }

    match &serve_result {
        Ok(()) => append_runtime_diag_log(&runtime_log_dir, "HOST_CLEAN_EXIT reason=pipe_server_stopped"),
        Err(err) => append_runtime_diag_log(
            &runtime_log_dir,
            &format!("HOST_EXIT_ERROR error={err}"),
        ),
    }

    drop(direct_invite_runner);
    drop(ft_server);
    drop(companion);
    terminal_mgr.shutdown();
    if real_host_mode && recovery_exit.load_pending().is_some() {
        let confirmed_idle = !companion_ctx_exit.has_active_lease()
            && matches!(
                piulink_host_core::stream_admin::get_stream_state_on_port(
                    admin_port_for_bg,
                    host_fp_for_bg.as_deref(),
                ),
                Ok(s) if !s.is_busy()
            );
        if confirmed_idle {
            if let Err(err) = recovery_exit.repair_desktop() {
                recovery_exit.append_diag_line(&format!("EXIT_REPAIR_ERROR error={err}"));
                eprintln!("[piulink-host] exit display repair failed: {err}");
            }
        }
    }
    serve_result
}

const POST_STREAM_GRACE_POLLS: u32 = 3; // >= 4.5s across 1500ms polls after active_streams drops to 0
const ORPHAN_IDLE_POLLS: u32 = 10; // ~15s idle grace for pre-stream prepare
const REPAIR_BACKOFF_SECS: &[u64] = &[15, 30, 60, 120, 300];

#[derive(Debug, Default)]
struct RecoveryWatcherState {
    saw_active: bool,
    post_stream_idle_polls: u32,
    orphan_idle_polls: u32,
    consecutive_repair_failures: u32,
    next_repair_after: Option<std::time::Instant>,
}

impl RecoveryWatcherState {
    fn in_backoff(&self, now: std::time::Instant) -> bool {
        self.next_repair_after.is_some_and(|deadline| now < deadline)
    }

    fn record_repair_success(&mut self) {
        self.consecutive_repair_failures = 0;
        self.next_repair_after = None;
    }

    fn record_repair_failure(&mut self, now: std::time::Instant) -> std::time::Duration {
        let idx = (self.consecutive_repair_failures as usize).min(REPAIR_BACKOFF_SECS.len() - 1);
        let delay = std::time::Duration::from_secs(REPAIR_BACKOFF_SECS[idx]);
        self.consecutive_repair_failures = self.consecutive_repair_failures.saturating_add(1);
        self.next_repair_after = Some(now + delay);
        delay
    }

    /// Advances one 1.5s poll tick and returns `true` when desktop recovery should be attempted.
    /// Admin poll errors (`state.is_none()`), active/pending stream state (`state.is_busy()`),
    /// and unexpired companion display leases all defer recovery.
    fn step(
        &mut self,
        state: Option<&piulink_host_core::stream_admin::StreamHostState>,
        has_active_lease: bool,
        has_pending_journal: bool,
    ) -> bool {
        let Some(st) = state else {
            // Admin poll error -> unknown state; defer recovery and do not advance idle counters.
            return false;
        };
        if st.active_streams > 0 {
            self.saw_active = true;
            self.post_stream_idle_polls = 0;
            self.orphan_idle_polls = 0;
            self.consecutive_repair_failures = 0;
            self.next_repair_after = None;
            return false;
        }
        if st.is_busy() || has_active_lease {
            self.post_stream_idle_polls = 0;
            self.orphan_idle_polls = 0;
            return false;
        }
        if self.saw_active {
            self.post_stream_idle_polls = self.post_stream_idle_polls.saturating_add(1);
            if self.post_stream_idle_polls >= POST_STREAM_GRACE_POLLS {
                self.saw_active = false;
                self.post_stream_idle_polls = 0;
                self.orphan_idle_polls = 0;
                return has_pending_journal;
            }
            return false;
        }
        if has_pending_journal {
            self.orphan_idle_polls = self.orphan_idle_polls.saturating_add(1);
            if self.orphan_idle_polls >= ORPHAN_IDLE_POLLS {
                self.orphan_idle_polls = 0;
                return true;
            }
        } else {
            self.orphan_idle_polls = 0;
        }
        false
    }
}

/// Runs headless pre-login companion + direct invite bridge spawned by `piulink-stream-service`
/// (`--prelogin-bridge`) until `PIULINK_PRELOGIN_HANDOFF_EVENT` is signaled on user sign-in.
fn run_prelogin_bridge(config: &HostConfig, args: &HostArgs) -> Result<()> {
    let authority_path = config.root_dir.join("device-access.json");
    let mut authority = DeviceAccessAuthority::open(authority_path)?;
    let tls_identity = HostTlsIdentity::load_or_create(&config.root_dir).ok();
    if let Some(id) = &tls_identity {
        let _ = authority.set_host_fingerprint(&id.spki_fingerprint_sha256_upper);
    }
    let host_fingerprint = tls_identity
        .as_ref()
        .map(|id| id.spki_fingerprint_sha256_upper.clone())
        .unwrap_or_else(|| authority.host_fingerprint().to_string());
    let shared_authority = Arc::new(Mutex::new(authority));
    let recovery = DisplayRecoveryJournal::new(config.root_dir.join("display-recovery.json"));
    let recovery_exit = recovery.clone();
    let host_fp_exit = host_fingerprint.clone();
    let admin_port_exit = config.derived_ports().admin;

    let companion_port = args.companion_port.unwrap_or(COMPANION_PORT);
    let bind_ip: std::net::IpAddr = if args.loopback {
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
    } else if let Some(explicit) = args.bind_ip.or_else(|| {
        std::env::var("PIULINK_HOST_BIND_IP")
            .ok()
            .and_then(|s| s.trim().parse().ok())
    }) {
        explicit
    } else if args.pipe_name.is_some() {
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
    } else {
        std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)
    };
    let bind_addr: SocketAddr = (bind_ip, companion_port).into();
    let mut companion_ctx = CompanionContext::new(host_fingerprint)
        .with_host_version(env!("CARGO_PKG_VERSION"))
        .with_identity_dir(config.root_dir.clone())
        .with_authority(shared_authority.clone())
        .with_paired_state_path(config.root_dir.join("state.json"))
        .with_recovery(recovery)
        .with_os_clipboard(false);
    if let Some(id) = &tls_identity {
        companion_ctx = companion_ctx.with_tls_identity(id);
    }
    let companion_ctx_exit = companion_ctx.clone();
    let (companion, saw_addr_in_use) = {
        let mut bound = None;
        let mut addr_in_use = false;
        for attempt in 0..6 {
            match DisplayCompanionServer::start_with_context(bind_addr, companion_ctx.clone()) {
                Ok(server) => {
                    bound = Some(server);
                    break;
                }
                Err(err) => {
                    if err.chain().any(|cause| {
                        cause.downcast_ref::<std::io::Error>().is_some_and(|io_err| {
                            io_err.kind() == std::io::ErrorKind::AddrInUse
                                || io_err.raw_os_error() == Some(10048)
                        })
                    }) {
                        addr_in_use = true;
                    }
                    if attempt < 5 {
                        eprintln!(
                            "[piulink-host] companion bind on {bind_addr} failed (attempt {}/6): {err}; retrying...",
                            attempt + 1
                        );
                        std::thread::sleep(std::time::Duration::from_millis(300));
                    } else {
                        eprintln!(
                            "[piulink-host] WARN: companion bind on {bind_addr} failed after 6 attempts: {err}; companion server disabled"
                        );
                    }
                }
            }
        }
        (bound, addr_in_use)
    };
    let companion = match companion {
        Some(server) => server,
        None if saw_addr_in_use => {
            return Err(anyhow::Error::new(AlreadyRunningError(format!(
                "prelogin companion listener port {bind_addr} is already in use by another PiuLink.Host instance"
            ))));
        }
        None => {
            return Err(anyhow::anyhow!(
                "prelogin companion listener failed to bind {bind_addr}"
            ));
        }
    };

    let direct_exe = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("piulink-direct.exe")))
        .unwrap_or_else(|| PathBuf::from("piulink-direct.exe"));
    let direct_invite_runner = DirectInviteRunner::spawn(
        shared_authority,
        config.root_dir.clone(),
        direct_exe,
    );

    append_runtime_diag_log(
        &config.root_dir,
        &format!("PRELOGIN_BRIDGE_START bind={bind_addr}"),
    );
    recovery_exit.append_diag_line(&format!("PRELOGIN_BRIDGE_START bind={bind_addr}"));

    wait_for_prelogin_handoff_event();

    append_runtime_diag_log(
        &config.root_dir,
        "PRELOGIN_BRIDGE_HANDOFF_EXIT reason=handoff_event_signaled",
    );
    recovery_exit.append_diag_line("PRELOGIN_BRIDGE_HANDOFF_EXIT reason=handoff_event_signaled");

    // Release TCP 48011 immediately on handoff so the signed-in user's PiuLink.Host can bind it.
    drop(companion);
    drop(direct_invite_runner);

    // Handle any orphaned pending display recovery safely if no stream or lease is active.
    if recovery_exit.load_pending().is_some() {
        let confirmed_idle = !companion_ctx_exit.has_active_lease()
            && matches!(
                piulink_host_core::stream_admin::get_stream_state_on_port(
                    admin_port_exit,
                    Some(host_fp_exit.as_str()),
                ),
                Ok(s) if !s.is_busy()
            );
        if confirmed_idle {
            append_runtime_diag_log(&config.root_dir, "PRELOGIN_BRIDGE_ORPHAN_REPAIR_START");
            match recovery_exit.repair_desktop() {
                Ok(report) => {
                    append_runtime_diag_log(
                        &config.root_dir,
                        &format!(
                            "PRELOGIN_BRIDGE_ORPHAN_REPAIR_DONE succeeded={} message={}",
                            report.succeeded, report.message
                        ),
                    );
                }
                Err(err) => {
                    recovery_exit
                        .append_diag_line(&format!("PRELOGIN_BRIDGE_ORPHAN_REPAIR_ERROR error={err}"));
                    append_runtime_diag_log(
                        &config.root_dir,
                        &format!("PRELOGIN_BRIDGE_ORPHAN_REPAIR_ERROR error={err}"),
                    );
                }
            }
        } else {
            append_runtime_diag_log(
                &config.root_dir,
                "PRELOGIN_BRIDGE_HANDOFF_DEFER_REPAIR reason=active_stream_or_lease",
            );
        }
    }
    Ok(())
}

#[cfg(windows)]
fn open_parent_process_sync_handle() -> (windows_sys::Win32::Foundation::HANDLE, bool) {
    use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, HANDLE};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess};
    const SYNCHRONIZE: u32 = 0x0010_0000;

    #[repr(C)]
    struct ProcessBasicInformation {
        exit_status: i32,
        peb_base_address: *mut std::ffi::c_void,
        affinity_mask: usize,
        base_priority: i32,
        unique_process_id: usize,
        inherited_from_unique_process_id: usize,
    }
    #[link(name = "ntdll")]
    extern "system" {
        fn NtQueryInformationProcess(
            process_handle: HANDLE,
            process_information_class: u32,
            process_information: *mut std::ffi::c_void,
            process_information_length: u32,
            return_length: *mut u32,
        ) -> i32;
    }

    let mut pbi: ProcessBasicInformation = unsafe { std::mem::zeroed() };
    let status = unsafe {
        NtQueryInformationProcess(
            GetCurrentProcess(),
            0, // ProcessBasicInformation
            (&mut pbi as *mut ProcessBasicInformation).cast(),
            std::mem::size_of::<ProcessBasicInformation>() as u32,
            std::ptr::null_mut(),
        )
    };
    if status != 0 || pbi.inherited_from_unique_process_id == 0 {
        return (std::ptr::null_mut(), false);
    }
    let parent_pid = pbi.inherited_from_unique_process_id as u32;
    let handle = unsafe { OpenProcess(SYNCHRONIZE, 0, parent_pid) };
    if handle.is_null() {
        let err = std::io::Error::last_os_error();
        let parent_exited = err.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32);
        return (std::ptr::null_mut(), parent_exited);
    }
    (handle, false)
}

#[cfg(windows)]
fn wait_for_prelogin_handoff_event() {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        OpenEventW, WaitForMultipleObjects, WaitForSingleObject,
    };
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_FAILED: u32 = 0xFFFF_FFFF;
    const HANDOFF_WAIT_SLICE_MS: u32 = 30 * 60 * 1000;
    const MAX_UNMONITORED_HANDOFF_WAIT: std::time::Duration =
        std::time::Duration::from_secs(2 * 60 * 60);
    const MAX_OVERALL_HANDOFF_WAIT: std::time::Duration =
        std::time::Duration::from_secs(24 * 60 * 60);

    let Ok(event_name) = std::env::var("PIULINK_PRELOGIN_HANDOFF_EVENT") else {
        eprintln!("[piulink-host] PIULINK_PRELOGIN_HANDOFF_EVENT is not set; exiting prelogin bridge");
        return;
    };
    let trimmed = event_name.trim();
    if trimmed.is_empty() {
        eprintln!("[piulink-host] PIULINK_PRELOGIN_HANDOFF_EVENT is empty; exiting prelogin bridge");
        return;
    }
    let (parent_handle, parent_already_exited) = open_parent_process_sync_handle();
    if parent_already_exited {
        eprintln!("[piulink-host] parent process already exited; exiting prelogin bridge");
        return;
    }

    let stop_handle: HANDLE = std::env::var("PIULINK_SERVICE_STOP_EVENT")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| {
            let w: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe { OpenEventW(SYNCHRONIZE, 0, w.as_ptr()) }
        })
        .unwrap_or(std::ptr::null_mut());

    let wide: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
    let mut handle = unsafe { OpenEventW(SYNCHRONIZE, 0, wide.as_ptr()) };
    let mut attempts = 0u32;
    while handle.is_null() && attempts < 60 {
        if !stop_handle.is_null()
            && unsafe { WaitForSingleObject(stop_handle, 0) } == WAIT_OBJECT_0
        {
            unsafe { CloseHandle(stop_handle) };
            if !parent_handle.is_null() {
                unsafe { CloseHandle(parent_handle) };
            }
            return;
        }
        if !parent_handle.is_null()
            && unsafe { WaitForSingleObject(parent_handle, 0) } == WAIT_OBJECT_0
        {
            eprintln!("[piulink-host] parent process exited while waiting for handoff event; exiting prelogin bridge");
            unsafe { CloseHandle(parent_handle) };
            if !stop_handle.is_null() {
                unsafe { CloseHandle(stop_handle) };
            }
            return;
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
        handle = unsafe { OpenEventW(SYNCHRONIZE, 0, wide.as_ptr()) };
        attempts += 1;
    }
    if handle.is_null() {
        eprintln!("[piulink-host] prelogin handoff event '{trimmed}' unavailable after 60s; exiting");
        if !stop_handle.is_null() {
            unsafe { CloseHandle(stop_handle) };
        }
        if !parent_handle.is_null() {
            unsafe { CloseHandle(parent_handle) };
        }
        return;
    }

    let mut handles: Vec<HANDLE> = Vec::with_capacity(3);
    handles.push(handle);
    let stop_idx = if !stop_handle.is_null() {
        handles.push(stop_handle);
        Some(handles.len() - 1)
    } else {
        None
    };
    let parent_idx = if !parent_handle.is_null() {
        handles.push(parent_handle);
        Some(handles.len() - 1)
    } else {
        None
    };

    let started = std::time::Instant::now();
    let deadline = if parent_idx.is_some() {
        MAX_OVERALL_HANDOFF_WAIT
    } else {
        MAX_UNMONITORED_HANDOFF_WAIT
    };
    loop {
        let wait = unsafe {
            WaitForMultipleObjects(
                handles.len() as u32,
                handles.as_ptr(),
                0,
                HANDOFF_WAIT_SLICE_MS,
            )
        };
        if wait == WAIT_TIMEOUT {
            let elapsed = started.elapsed();
            eprintln!(
                "[piulink-host] prelogin handoff wait timed out after {}s (deadline={}s, parent_monitored={})",
                elapsed.as_secs(),
                deadline.as_secs(),
                parent_idx.is_some()
            );
            if elapsed >= deadline {
                eprintln!(
                    "[piulink-host] prelogin handoff wait exceeded overall deadline ({}s); exiting cleanly",
                    deadline.as_secs()
                );
                break;
            }
            continue;
        }
        if wait == WAIT_FAILED {
            let err = std::io::Error::last_os_error();
            eprintln!("[piulink-host] WaitForMultipleObjects on prelogin handoff failed: {err}");
            break;
        }
        let signaled_idx = (wait - WAIT_OBJECT_0) as usize;
        if parent_idx == Some(signaled_idx) {
            eprintln!("[piulink-host] parent process exited; exiting prelogin bridge");
        } else if stop_idx == Some(signaled_idx) {
            eprintln!("[piulink-host] service stop event signaled; exiting prelogin bridge");
        }
        break;
    }
    if !parent_handle.is_null() {
        unsafe { CloseHandle(parent_handle) };
    }
    if !stop_handle.is_null() {
        unsafe { CloseHandle(stop_handle) };
    }
    unsafe { CloseHandle(handle) };
}

#[cfg(not(windows))]
fn wait_for_prelogin_handoff_event() {}

#[cfg(windows)]
fn enable_per_monitor_v2_dpi_awareness() {
    #[link(name = "user32")]
    extern "system" {
        fn SetProcessDpiAwarenessContext(value: isize) -> i32;
    }
    // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = (DPI_AWARENESS_CONTEXT)-4
    unsafe {
        let _ = SetProcessDpiAwarenessContext(-4isize);
    }
}

#[cfg(windows)]
fn attach_parent_console_preserving_stdio() {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_UNKNOWN};
    use windows_sys::Win32::System::Console::{
        AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE,
        STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };

    let std_ids = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];
    let saved: [_; 3] = std_ids.map(|id| {
        let handle = unsafe { GetStdHandle(id) };
        let valid = !handle.is_null() && handle != INVALID_HANDLE_VALUE;
        let redirected = valid && unsafe { GetFileType(handle) } != FILE_TYPE_UNKNOWN;
        (id, handle, redirected)
    });
    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } != 0 {
        for (id, handle, redirected) in saved {
            if redirected {
                unsafe {
                    let _ = SetStdHandle(id, handle);
                }
            }
        }
    }
}

fn main() -> ExitCode {
    #[cfg(windows)]
    enable_per_monitor_v2_dpi_awareness();
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args.first().map(String::as_str) == Some("mcp") {
        return ExitCode::from(cli::run_cli(&raw_args));
    }
    if raw_args.first().map(String::as_str) == Some("--cli") {
        #[cfg(windows)]
        attach_parent_console_preserving_stdio();
        return ExitCode::from(cli::run_cli(&raw_args[1..]));
    }
    #[cfg(windows)]
    piulink_host_core::microphone::recover_pending_default_capture_endpoints();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if err.downcast_ref::<AlreadyRunningError>().is_some() {
                if !raw_args.iter().any(|a| a.eq_ignore_ascii_case("--silent")) {
                    eprintln!("PiuLink.Host error: {err}");
                }
                ExitCode::from(EXIT_ALREADY_RUNNING)
            } else {
                eprintln!("PiuLink.Host error: {err}");
                ExitCode::FAILURE
            }
        }
    }
}

fn next_tailscale_probe_delay(attempt: usize, ready: bool) -> std::time::Duration {
    if ready {
        return std::time::Duration::from_secs(60);
    }
    const BOOT_BACKOFF_SECS: [u64; 4] = [5, 15, 30, 60];
    let secs = BOOT_BACKOFF_SECS
        .get(attempt)
        .copied()
        .unwrap_or(60);
    std::time::Duration::from_secs(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tailscale_probe_delay_ramps_on_boot_then_refreshes_every_minute() {
        assert_eq!(
            next_tailscale_probe_delay(0, false),
            std::time::Duration::from_secs(5)
        );
        assert_eq!(
            next_tailscale_probe_delay(1, false),
            std::time::Duration::from_secs(15)
        );
        assert_eq!(
            next_tailscale_probe_delay(2, false),
            std::time::Duration::from_secs(30)
        );
        assert_eq!(
            next_tailscale_probe_delay(3, false),
            std::time::Duration::from_secs(60)
        );
        assert_eq!(
            next_tailscale_probe_delay(10, false),
            std::time::Duration::from_secs(60)
        );
        assert_eq!(
            next_tailscale_probe_delay(0, true),
            std::time::Duration::from_secs(60)
        );
    }

    #[test]
    fn parses_headless_and_msi_flags() {
        let args: Vec<String> = vec![
            "--silent".into(),
            "--pipe-name".into(),
            "ATIPiuLabs.PiuLink.Host.Test.123".into(),
        ];
        let parsed = parse_args(&args).unwrap();
        assert!(parsed.silent);
        assert_eq!(
            parsed.pipe_name.as_deref(),
            Some("ATIPiuLabs.PiuLink.Host.Test.123")
        );

        let msi = parse_args(&["--msi-install-display".into()]).unwrap();
        assert_eq!(msi.msi_action.as_deref(), Some("--msi-install-display"));

        let audio = parse_args(&["--save-setup-audio".into()]).unwrap();
        assert_eq!(audio.audio_action.as_deref(), Some("--save-setup-audio"));

        let prelogin = parse_args(&["--prelogin-bridge".into()]).unwrap();
        assert!(prelogin.prelogin_bridge);
        assert!(prelogin.silent);

        let sign_in = parse_args(&["--sign-in".into()]).unwrap();
        assert!(sign_in.silent);
        assert!(!sign_in.prelogin_bridge);
    }

    #[test]
    fn recovery_watcher_respects_grace_window_leases_pending_gates_and_poll_errors() {
        use piulink_host_core::stream_admin::StreamHostState;

        let mk = |active: u32, launch_pending: bool, display_prepared: bool| StreamHostState {
            active_streams: active,
            active_stream_fingerprints: Vec::new(),
            current_application_id: 0,
            launch_pending,
            display_prepared,
            busy: active > 0 || launch_pending || display_prepared,
            live_video_resize: true,
            live_video_frame_rate: true,
            per_session_capture_output: true,
            live_display_inventory: true,
            displays: Vec::new(),
        };

        let mut watcher = RecoveryWatcherState::default();
        // Active stream starts.
        assert!(!watcher.step(Some(&mk(1, false, false)), false, true));
        assert!(watcher.saw_active);

        // Stream drops to 0, but admin poll errors must NEVER trigger recovery.
        assert!(!watcher.step(None, false, true));
        assert!(!watcher.step(None, false, true));

        // Unexpired companion lease or pending launch gate defers recovery.
        assert!(!watcher.step(Some(&mk(0, true, false)), false, true));
        assert!(!watcher.step(Some(&mk(0, false, true)), false, true));
        assert!(!watcher.step(Some(&mk(0, false, false)), true, true));

        // Confirmed idle requires POST_STREAM_GRACE_POLLS consecutive polls (>= 4.5s).
        for _ in 0..(POST_STREAM_GRACE_POLLS - 1) {
            assert!(!watcher.step(Some(&mk(0, false, false)), false, true));
        }
        assert!(watcher.step(Some(&mk(0, false, false)), false, true));
    }
}
