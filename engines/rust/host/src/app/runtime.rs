use crate::{
    admin, app_catalog, audio_route, bootstrap, diagnostics, diagnostics_history, display,
    display_modes, gamestream_warning, identity::Identity, listener::Bind, mdns, nvprefs,
    owned_vdd_client, peer_limit, secure_capture_client, secure_input_client, session,
    stream_mouse_keys, teardown_watchdog, upnp_worker, windows_credentials,
};
use super::host::{Host, HostConnectionGuard};
use anyhow::{ensure, Context, Result};
use std::{
    env,
    io,
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

pub(crate) fn next_connection<T>(
    incoming: &mut impl Iterator<Item = io::Result<T>>,
) -> io::Result<Option<T>> {
    for result in incoming {
        match result {
            Ok(socket) => return Ok(Some(socket)),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::TimedOut
                ) =>
            {
                thread::sleep(Duration::from_millis(25));
                continue
            }
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

pub(crate) const MAX_CONNECTIONS: usize = 32;
// One peer may not hold more than a quarter of the shared connection slots.
pub(crate) const MAX_CONNECTIONS_PER_PEER: usize = 8;
// A silent or trickling peer is evicted quickly; `request()` keeps the absolute
// 10s header deadline and the TLS handshake keeps its own 10s deadline.
pub(crate) const PRE_HEADER_IDLE_SECS: u64 = 2;

pub(crate) fn listen(host: Arc<Host>, listener: TcpListener, secure: bool) -> io::Result<()> {
    let mut incoming = listener.incoming();
    while let Some(socket) = next_connection(&mut incoming)? {
        let Ok(peer) = socket.peer_addr() else {
            continue;
        };
        let Some(peer_slot) = host.peers.try_acquire(peer.ip()) else {
            continue;
        };
        let Some(conn_guard) = HostConnectionGuard::try_acquire(&host, MAX_CONNECTIONS) else {
            continue;
        };
        thread::spawn(move || {
            let _peer_slot = peer_slot;
            let conn_guard = conn_guard;
            if let Err(error) = conn_guard.0.serve(socket, secure) {
                eprintln!("Host connection closed: {error}");
            }
        });
    }
    Ok(())
}

fn owned_vdd_lease_active() -> bool {
    let base = env::var_os("ProgramData")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\ProgramData"));
    base.join("PiuLink").join("owned-vdd-lease.marker").is_file()
}

fn pending_display_recovery_journal_exists_in(
    profile_local_appdata: Option<&std::ffi::OsStr>,
    local_appdata: Option<&std::ffi::OsStr>,
) -> bool {
    for root in [profile_local_appdata, local_appdata].into_iter().flatten() {
        if !root.is_empty()
            && std::path::PathBuf::from(root)
                .join("PiuLink")
                .join("RustHost")
                .join("display-recovery.json")
                .is_file()
        {
            return true;
        }
    }
    false
}

fn pending_display_recovery_journal_exists() -> bool {
    pending_display_recovery_journal_exists_in(
        env::var_os("PIULINK_PROFILE_LOCALAPPDATA").as_deref(),
        env::var_os("LOCALAPPDATA").as_deref(),
    )
}

/// Probes whether `PiuLink.Host.exe` is actually alive by checking its LocalAccess
/// named pipe (`\\.\pipe\ATIPiuLabs.PiuLink.Host.LocalAccess.v1`) or companion
/// TCP port (`127.0.0.1:48011`).
fn is_companion_host_alive() -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_SEM_TIMEOUT};
    use windows_sys::Win32::System::Pipes::WaitNamedPipeW;

    let pipe_name: Vec<u16> = r"\\.\pipe\ATIPiuLabs.PiuLink.Host.LocalAccess.v1"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    if unsafe { WaitNamedPipeW(pipe_name.as_ptr(), 200) } != 0 {
        return true;
    }
    if unsafe { GetLastError() } == ERROR_SEM_TIMEOUT {
        // Pipe exists and is currently busy handling a client -> PiuLink.Host.exe is alive.
        return true;
    }
    let probe_addr = std::net::SocketAddr::from(([127, 0, 0, 1], 48011));
    TcpStream::connect_timeout(&probe_addr, Duration::from_millis(250)).is_ok()
}

fn managed_companion_active_from(
    exe: Option<&std::path::Path>,
    profile_local_appdata: Option<&std::ffi::OsStr>,
    local_appdata: Option<&std::ffi::OsStr>,
    companion_live: bool,
) -> bool {
    if !companion_live {
        return false;
    }
    if let Some(exe) = exe {
        if exe.with_file_name("piulink-device-access.required").is_file() {
            return true;
        }
        // Installed managed suite layout: <install>\engine\piulink-stream-host.exe + <install>\PiuLink.Host.exe
        if exe
            .parent()
            .and_then(|p| p.parent())
            .is_some_and(|p| p.join("PiuLink.Host.exe").is_file())
        {
            return true;
        }
    }
    pending_display_recovery_journal_exists_in(profile_local_appdata, local_appdata)
}

fn managed_companion_active() -> bool {
    let exe = env::current_exe().ok();
    let live = is_companion_host_alive();
    managed_companion_active_from(
        exe.as_deref(),
        env::var_os("PIULINK_PROFILE_LOCALAPPDATA").as_deref(),
        env::var_os("LOCALAPPDATA").as_deref(),
        live,
    )
}

pub(crate) fn release_leased_owned_vdd(owned_vdd: Option<&owned_vdd_client::Client>) {
    if managed_companion_active() {
        return;
    }
    let lease_pending = owned_vdd_lease_active();
    let journal_pending = pending_display_recovery_journal_exists();
    if !lease_pending && !journal_pending {
        return;
    }
    recover_display_before_disabling_owned_vdd(
        "startup orphan recovery",
        owned_vdd,
        lease_pending,
        journal_pending,
    );
}

fn run_companion_repair_desktop_blocking(timeout: Duration) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(exe) = env::current_exe() else {
        return false;
    };
    let Some(host_exe) = exe
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.join("PiuLink.Host.exe"))
        .filter(|p| p.is_file())
    else {
        return false;
    };
    let mut child = match std::process::Command::new(&host_exe)
        .arg("--repair-desktop")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            eprintln!(
                "PiuLink Rust Host: could not spawn {} --repair-desktop: {err}",
                host_exe.display()
            );
            return false;
        }
    };
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    eprintln!(
                        "PiuLink Rust Host: {} --repair-desktop timed out after {}s",
                        host_exe.display(),
                        timeout.as_secs()
                    );
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(err) => {
                eprintln!(
                    "PiuLink Rust Host: waiting on {} --repair-desktop failed: {err}",
                    host_exe.display()
                );
                return false;
            }
        }
    }
}

fn recover_display_before_disabling_owned_vdd_with(
    context_label: &str,
    lease_pending: bool,
    journal_pending: bool,
    mut wake_displays: impl FnMut(),
    mut recover_display_modes: impl FnMut() -> anyhow::Result<()>,
    mut run_companion_repair: impl FnMut() -> bool,
    mut check_safe_detach: impl FnMut() -> bool,
    mut fallback_ccd_detach: impl FnMut() -> bool,
    mut disable_owned_vdd: impl FnMut() -> anyhow::Result<()>,
) -> bool {
    if !lease_pending && !journal_pending {
        return false;
    }
    wake_displays();

    // 1. Restore HDR / Mode / Topology leases FIRST while the owned VDD is still attached,
    //    so per-monitor HDR/mode state on the VDD restores cleanly before detaching.
    if let Err(err) = recover_display_modes() {
        eprintln!("PiuLink Rust Host: {context_label} display_modes recovery error: {err:#}");
    }

    // 2. If companion `display-recovery.json` is pending, run `PiuLink.Host.exe --repair-desktop`
    //    synchronously (bounded timeout) so detached physical displays are re-attached first.
    if journal_pending {
        let _ = run_companion_repair();
    }

    if !lease_pending {
        return false;
    }

    // 3. Verify a physical display is active and the owned VDD is detached in CCD; if not,
    //    invoke the pure-CCD emergency physical-display activation fallback.
    let mut safe_to_disable = check_safe_detach();
    if !safe_to_disable {
        safe_to_disable = fallback_ccd_detach() && check_safe_detach();
    }

    // 4. Only disable the owned VDD after confirming an active physical display is online,
    //    never leaving Windows with zero active displays (black screen).
    if !safe_to_disable {
        eprintln!(
            "PiuLink Rust Host: {context_label} deferring owned VDD disable because no active physical display is attached yet"
        );
        return false;
    }
    if let Err(err) = disable_owned_vdd() {
        eprintln!(
            "PiuLink Rust Host: {context_label} failed to disable leased owned VDD: {err}"
        );
        return false;
    }
    true
}

fn recover_display_before_disabling_owned_vdd(
    context_label: &str,
    owned_vdd: Option<&owned_vdd_client::Client>,
    lease_pending: bool,
    journal_pending: bool,
) {
    recover_display_before_disabling_owned_vdd_with(
        context_label,
        lease_pending,
        journal_pending,
        || {
            crate::display_power::wake();
            let _ = crate::secure_input_client::wake_display();
        },
        display_modes::recover_pending,
        || run_companion_repair_desktop_blocking(Duration::from_secs(15)),
        || display::safe_owned_monitor_detach().unwrap_or(false),
        || display::activate_physical_and_detach_owned_monitor().unwrap_or(false),
        || {
            if let Some(client) = owned_vdd {
                client.request(owned_vdd_client::Action::Disable)?;
            }
            Ok(())
        },
    );
}

/// Post-`SessionEnded` fallback executed after a short grace delay when no new
/// session has started: if `PiuLink.Host.exe` is NOT alive while an owned VDD
/// lease marker or `display-recovery.json` is still pending, restore physical
/// displays first and only then disable the leased owned VDD so the user is
/// never left on a zero-display black screen.
fn recover_orphaned_display_after_session_end(owned_vdd: Option<&owned_vdd_client::Client>) {
    if is_companion_host_alive() {
        return;
    }
    let lease_pending = owned_vdd_lease_active();
    let journal_pending = pending_display_recovery_journal_exists();
    if !lease_pending && !journal_pending {
        return;
    }
    eprintln!(
        "PiuLink Rust Host: post-session fallback detected PiuLink.Host.exe is not alive (owned_vdd_lease={lease_pending}, display_recovery_journal={journal_pending}); recovering display"
    );
    recover_display_before_disabling_owned_vdd(
        "post-session fallback",
        owned_vdd,
        lease_pending,
        journal_pending,
    );
}

const DEFAULT_INSTALLED_HTTP_PORT: u16 = 48989;
const LEGACY_INSTALLED_HTTP_PORT: u16 = 47989;

fn is_external_sunshine_image_path(image_path: &str) -> bool {
    let trimmed = image_path.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    !lower.contains("piulink host") && !lower.contains("piulink-stream-service")
}

fn is_external_sunshine_service_installed() -> bool {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
        REG_EXPAND_SZ, REG_SZ,
    };

    let subkey: Vec<u16> = r"SYSTEM\CurrentControlSet\Services\SunshineService"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let val_name: Vec<u16> = "ImagePath"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            0,
            KEY_READ,
            &mut hkey,
        ) != 0
        {
            return false;
        }
        let mut reg_type: u32 = 0;
        let mut size: u32 = 0;
        let rc = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            std::ptr::null_mut(),
            &mut reg_type,
            std::ptr::null_mut(),
            &mut size,
        );
        if rc != 0 || size < 2 || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) {
            RegCloseKey(hkey);
            return false;
        }
        let mut buf: Vec<u16> = vec![0; (size as usize + 1) / 2];
        let rc = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            std::ptr::null_mut(),
            &mut reg_type,
            buf.as_mut_ptr() as *mut u8,
            &mut size,
        );
        RegCloseKey(hkey);
        if rc != 0 {
            return false;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let path = String::from_utf16_lossy(&buf[..end]);
        is_external_sunshine_image_path(&path)
    }
}

pub(crate) fn rewrite_host_conf_port_text(existing: &str, new_port: u16) -> String {
    let mut lines: Vec<String> = existing
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|raw| {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
                return true;
            }
            match trimmed.split_once('=') {
                Some((k, _)) => !k.trim().eq_ignore_ascii_case("port"),
                None => true,
            }
        })
        .map(ToOwned::to_owned)
        .collect();
    lines.push(format!("port = {new_port}"));
    format!("{}\n", lines.join("\n"))
}

fn migrate_host_conf_port(profile: &std::path::Path, new_port: u16) -> std::io::Result<()> {
    let path = profile.join("host.conf");
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    let updated = rewrite_host_conf_port_text(&existing, new_port);
    let tmp = profile.join(format!("host.conf.migrate-{}.tmp", std::process::id()));
    std::fs::write(&tmp, updated.as_bytes())?;
    if let Err(err) = std::fs::rename(&tmp, &path) {
        // On Windows rename fails if destination exists; fall back to direct write + cleanup.
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(&path, updated.as_bytes()).map_err(|_| err)?;
    }
    Ok(())
}

#[path = "../configured_port.rs"]
mod configured_port;
pub(crate) use configured_port::{is_valid_configured_port, parse_configured_port};

fn configured_installed_port(profile: &std::path::Path) -> u16 {
    std::fs::read_to_string(profile.join("host.conf"))
        .ok()
        .and_then(|text| parse_configured_port(&text))
        .unwrap_or(DEFAULT_INSTALLED_HTTP_PORT)
}

const MAX_COMPANION_WATCHDOG_FAILURES: u32 = 10;

fn companion_watchdog_backoff(failures: u32) -> Duration {
    match failures {
        0 | 1 => Duration::from_secs(12),
        2 => Duration::from_secs(24),
        3 => Duration::from_secs(60),
        _ => Duration::from_secs(300),
    }
}

#[derive(Default)]
struct CompanionWatchdogState {
    consecutive_failures: u32,
}

impl CompanionWatchdogState {
    fn record_failure(&mut self) -> Option<(u32, Duration)> {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures > MAX_COMPANION_WATCHDOG_FAILURES {
            return None;
        }
        Some((
            self.consecutive_failures,
            companion_watchdog_backoff(self.consecutive_failures),
        ))
    }

    fn record_alive(&mut self) {
        self.consecutive_failures = 0;
    }
}

fn sleep_interruptible(duration: Duration, stop: &AtomicBool) -> bool {
    let deadline = std::time::Instant::now() + duration;
    loop {
        if stop.load(Ordering::Acquire) {
            return true;
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return false;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(500)));
    }
}

fn spawn_companion_host_watchdog(stop: Arc<AtomicBool>) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    let Ok(exe) = env::current_exe() else { return; };
    let Some(host_exe) = exe
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.join("PiuLink.Host.exe"))
        .filter(|p| p.is_file())
    else {
        return;
    };
    if let Err(error) = std::thread::Builder::new()
        .name("companion-host-watchdog".to_string())
        .spawn(move || {
            // Give the service-launched user tray (--sign-in / WaitForShellAsync) time to bind 48011.
            if sleep_interruptible(Duration::from_secs(15), &stop) {
                return;
            }
            let mut state = CompanionWatchdogState::default();
            while !stop.load(Ordering::Acquire) {
                let alive = is_companion_host_alive();
                if !alive {
                    let Some((attempt, delay)) = state.record_failure() else {
                        eprintln!(
                            "Companion host watchdog stopped after {MAX_COMPANION_WATCHDOG_FAILURES} consecutive failures"
                        );
                        break;
                    };
                    if let Err(error) = std::process::Command::new(&host_exe)
                        .arg("--silent")
                        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
                        .spawn()
                    {
                        eprintln!(
                            "Companion host watchdog could not spawn {} (attempt {attempt}/{MAX_COMPANION_WATCHDOG_FAILURES}): {error}",
                            host_exe.display()
                        );
                    }
                    if sleep_interruptible(delay, &stop) {
                        break;
                    }
                } else {
                    state.record_alive();
                    if sleep_interruptible(Duration::from_secs(5), &stop) {
                        break;
                    }
                }
            }
        })
    {
        eprintln!("Companion host watchdog thread could not start: {error}");
    }
}

pub(crate) fn run() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    if args.len() == 2 && args[1] == "--recover-audio" {
        return audio_route::recover_on_start();
    }
    if args.len() == 2 && args[1] == "--restore-nvprefs-undo" {
        return nvprefs::restore_legacy_undo();
    }
    if args.len() == 2 && args[1] == "--recover-worker-state" {
        let graphics = nvprefs::restore_legacy_undo();
        let mouse_keys = stream_mouse_keys::recover();
        let display_mode = if managed_companion_active() {
            Ok(())
        } else {
            display_modes::recover_pending()
        };
        let audio = audio_route::recover_on_start()
            .and(audio_route::recover_display_context());
        if let Err(ref error) = audio {
            eprintln!("Audio worker recovery: {error:#}");
        }
        if let Err(ref error) = graphics {
            eprintln!("NVIDIA worker recovery: {error:#}");
        }
        if let Err(ref error) = mouse_keys {
            eprintln!("Mouse Keys worker recovery: {error:#}");
        }
        if let Err(ref error) = display_mode {
            eprintln!("Display worker recovery: {error:#}");
        }
        return audio.and(graphics).and(mouse_keys).and(display_mode);
    }
    let (stop_event, owned_vdd, owned_vdd_fallback) = match &args[1..] {
        [installed, option, id] if installed == "--installed" && option == "--service-stop" => {
            let id = uuid::Uuid::parse_str(id)?;
            let stop = teardown_watchdog::open_service_stop(id)?;
            if stop.system_owned {
                secure_input_client::configure(id);
                secure_capture_client::configure(id);
            }
            let broker = stop.system_owned.then(|| owned_vdd_client::Client::new(id));
            let fallback_broker = stop
                .system_owned
                .then(|| Arc::new(owned_vdd_client::Client::new(id)));
            (Some(stop), broker, fallback_broker)
        }
        _ => (None, None, None),
    };
    let installed = stop_event.is_some() || (args.len() == 2 && args[1] == "--installed");
    let managed_profile = env::var_os("PIULINK_PROFILE_LOCALAPPDATA")
        .filter(|path| !path.is_empty())
        .or_else(|| env::var_os("LOCALAPPDATA"))
        .map(|path| std::path::PathBuf::from(path).join("PiuLink").join("RustHost"));

    struct WatchdogStopGuard(Arc<AtomicBool>);
    impl Drop for WatchdogStopGuard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    let watchdog_stop = Arc::new(AtomicBool::new(false));
    let _watchdog_guard = WatchdogStopGuard(watchdog_stop.clone());

    let (profile, port, name, standalone_bind, gated) = if installed {
        let profile = managed_profile.clone().context("missing Windows user profile")?;
        bootstrap::installed(&profile, &env::current_exe()?)?;
        if env::var_os("PIULINK_PROFILE_LOCALAPPDATA").is_none() {
            bootstrap::ensure_managed_credential(&profile)?;
        }
        // Never spawn PiuLink.Host.exe --silent from a SYSTEM-owned pre-login host:
        // it would steal the single-instance pipe and block the user-session tray after sign-in.
        if !stop_event.as_ref().is_some_and(|stop| stop.system_owned) {
            spawn_companion_host_watchdog(watchdog_stop);
        }
        let mut port = configured_installed_port(&profile);
        if port == LEGACY_INSTALLED_HTTP_PORT && is_external_sunshine_service_installed() {
            match migrate_host_conf_port(&profile, DEFAULT_INSTALLED_HTTP_PORT) {
                Ok(()) => {
                    eprintln!(
                        "PiuLink Rust Host: detected standalone SunshineService while host.conf used legacy port {LEGACY_INSTALLED_HTTP_PORT}; migrated to {DEFAULT_INSTALLED_HTTP_PORT}."
                    );
                    port = DEFAULT_INSTALLED_HTTP_PORT;
                }
                Err(err) => {
                    eprintln!(
                        "PiuLink Rust Host: failed to migrate legacy port {LEGACY_INSTALLED_HTTP_PORT} to {DEFAULT_INSTALLED_HTTP_PORT}: {err}"
                    );
                }
            }
        }
        (
            profile,
            port,
            env::var("COMPUTERNAME")?,
            None,
            true,
        )
    } else {
        ensure!(
            args.len() == 4,
            "usage: piulink-stream-host PROFILE HTTP_PORT HOST_NAME or --installed"
        );
        let port = args[2].parse::<u16>()?;
        ensure!(port > 5 && port <= u16::MAX - 21, "invalid base port");
        let bind = Bind::development(
            &env::var("PIULINK_BIND_ADDRESS").unwrap_or_else(|_| "127.0.0.1".into()),
        )?;
        let gated = !bind.is_loopback()
            || env::current_exe()?
                .with_file_name("piulink-device-access.required")
                .try_exists()?;
        (
            std::path::PathBuf::from(&args[1]),
            port,
            args[3].clone(),
            Some(bind),
            gated,
        )
    };
    let managed = installed || managed_profile
        .and_then(|managed| managed.canonicalize().ok())
        .is_some_and(|managed| profile.canonicalize().is_ok_and(|path| path == managed));
    let identity = if installed { Identity::open(&profile)? } else { Identity::open_or_create(&profile)? };
    if let Err(error) = stream_mouse_keys::recover() {
        eprintln!("Mouse Keys: pending session restoration: {error:#}");
    }
    let catalog = app_catalog::Catalog::open(
        &profile,
        env::current_exe()?
            .parent()
            .context("missing engine directory")?
            .into(),
        installed,
    )?;
    let bind = match standalone_bind {
        Some(bind) => bind,
        None => catalog.configured_bind()?,
    };
    let mut port = port;
    let (http, https) = match (bind.tcp(port), bind.tcp(port - 5)) {
        (Ok(http), Ok(https)) => (http, https),
        (http_res, https_res)
            if installed
                && port == LEGACY_INSTALLED_HTTP_PORT
                && (http_res
                    .as_ref()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::AddrInUse)
                    || https_res
                        .as_ref()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::AddrInUse)) =>
        {
            drop(http_res);
            drop(https_res);
            if let Err(err) = migrate_host_conf_port(&profile, DEFAULT_INSTALLED_HTTP_PORT) {
                eprintln!(
                    "PiuLink Rust Host: failed to persist port migration {LEGACY_INSTALLED_HTTP_PORT} -> {DEFAULT_INSTALLED_HTTP_PORT}: {err}"
                );
            } else {
                eprintln!(
                    "PiuLink Rust Host: legacy port {LEGACY_INSTALLED_HTTP_PORT} is already in use (likely by Sunshine); migrated host.conf to {DEFAULT_INSTALLED_HTTP_PORT}."
                );
            }
            port = DEFAULT_INSTALLED_HTTP_PORT;
            (bind.tcp(port)?, bind.tcp(port - 5)?)
        }
        (http_res, https_res) => (http_res?, https_res?),
    };
    let management = gated
        .then(|| TcpListener::bind((Ipv4Addr::LOCALHOST, port + 1)))
        .transpose()?;
    let mut sessions = session::Sessions::new(
        bind,
        port,
        catalog.stream_audio.then(|| catalog.sinks.clone()),
        catalog.fec_percentage,
        catalog.ping_timeout,
        catalog.input,
        diagnostics_history::open(&profile),
    )?;
    if stop_event.as_ref().is_some_and(|stop| stop.system_owned) {
        if crate::teardown_watchdog::session_guardian_enabled() {
            sessions.enable_teardown_watchdog()?;
        } else {
            eprintln!("Session guardian teardown watchdog disabled by sessionGuardian preference");
        }
    }
    if !gated {
        sessions.recover_display_on_start();
    }
    if installed {
        release_leased_owned_vdd(owned_vdd.as_ref());
        let fallback_vdd = owned_vdd_fallback;
        sessions.set_on_session_ended(Arc::new(move || {
            recover_orphaned_display_after_session_end(fallback_vdd.as_deref());
        }));
    }
    let audio_recovery = audio_route::recover_while_running()
        .and(audio_route::recover_display_context());
    if let Err(error) = &audio_recovery {
        eprintln!("Audio: pending output restoration: {error}");
    }
    if installed {
        sessions.configure_nvidia(catalog.nvidia_high_power, catalog.nvidia_global_dxgi);
    }
    if audio_recovery.is_err() {
        sessions.diagnostics().record(diagnostics::Event::AudioRecoveryFailed);
    }
    let mut upnp = Vec::new();
    if catalog.upnp && gated {
        for result in [
            bind.upnp_ipv4().map(|source| upnp_worker::Worker::start(source, port)),
            bind.upnp_ipv6().map(|source| upnp_worker::Worker::start_ipv6(source, port)),
        ].into_iter().flatten() {
            match result {
                Ok(worker) => upnp.push(worker),
                Err(error) => {
                    sessions.diagnostics().record(diagnostics::Event::UpnpUnavailable);
                    eprintln!("UPnP worker unavailable: {error}");
                }
            }
        }
    }
    let discovery = mdns::Publisher::start(name.clone(), http.local_addr()?).unwrap_or_else(|error| {
        sessions.diagnostics().record(diagnostics::Event::DiscoveryUnavailable);
        eprintln!("Windows mDNS discovery could not start: {error}");
        None
    });
    let host = Arc::new(Host {
        identity,
        sessions,
        catalog,
        advertised_encoder: Mutex::default(),
        name,
        port,
        connections: AtomicUsize::new(0),
        peers: peer_limit::PeerLimiter::new(MAX_CONNECTIONS_PER_PEER),
        gate: gated.then(admin::Gate::default),
        owned_vdd,
        upnp,
        discovery: Mutex::new(discovery),
    });
    host.sessions.diagnostics().record(diagnostics::Event::ListenersReady);
    if let Some(management) = management {
        let prelogin = env::var_os("PIULINK_PROFILE_LOCALAPPDATA").is_some();
        let credentials = if prelogin {
            admin::CredentialMode::PreloginOnly
        } else if managed {
            admin::CredentialMode::Managed {
                vault: windows_credentials::WindowsVault::canonical(),
                installed,
            }
        } else {
            admin::CredentialMode::Standalone
        };
        admin::start(host.clone(), management, credentials)?;
    }
    let secure = host.clone();
    thread::Builder::new().name("piulink-https".into()).spawn(move || {
        if let Err(error) = listen(secure.clone(), https, true) {
            eprintln!("HTTPS listener failed: {error}");
            secure.shutdown(1);
        }
    })?;
    let startup = host.clone();
    thread::spawn(move || {
        let event = match startup.video_selection() {
            Ok(Some(_)) => diagnostics::Event::VideoEncoderReady,
            Ok(None) => diagnostics::Event::VideoEncoderUnavailable,
            Err(error) => {
                eprintln!("Video encoder discovery at startup: {error}");
                diagnostics::Event::VideoEncoderUnavailable
            }
        };
        startup.sessions.diagnostics().record(event);
    });
    gamestream_warning::warn_if_enabled_on_default_port(port);
    println!("PiuLink Rust Host listening on {bind} port {port}");
    if let Some(event) = stop_event {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::{WaitForSingleObject, INFINITE}};
        // The main listener keeps its normal error/exit behavior. A service stop thread
        // drains all media and application workers before ending the process.
        let managed = host.clone();
        thread::Builder::new().name("piulink-service-stop".into()).spawn(move || {
            if unsafe { WaitForSingleObject(event.event.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0 {
                std::process::exit(1);
            }
            managed.shutdown(0);
        })?;
    }
    if let Err(error) = listen(host.clone(), http, false) {
        eprintln!("HTTP listener failed: {error}");
        host.shutdown(1);
    }
    host.shutdown(0)
}

#[cfg(test)]
mod tests {
    use super::{
        companion_watchdog_backoff, managed_companion_active_from,
        recover_display_before_disabling_owned_vdd_with, CompanionWatchdogState,
        MAX_COMPANION_WATCHDOG_FAILURES,
    };
    use std::time::Duration;

    #[test]
    fn managed_companion_active_requires_live_process_not_just_files_on_disk() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-managed-companion-test-{}",
            std::process::id()
        ));
        let engine_dir = dir.join("engine");
        let rust_host_dir = dir.join("appdata").join("PiuLink").join("RustHost");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&engine_dir).unwrap();
        std::fs::create_dir_all(&rust_host_dir).unwrap();
        let exe = engine_dir.join("piulink-stream-host.exe");
        std::fs::write(&exe, b"").unwrap();
        std::fs::write(dir.join("PiuLink.Host.exe"), b"").unwrap();
        std::fs::write(rust_host_dir.join("display-recovery.json"), b"{}").unwrap();

        let appdata = dir.join("appdata");
        // Even with PiuLink.Host.exe and display-recovery.json on disk, a dead companion
        // must report false so piulink-stream-host does NOT skip owned VDD release.
        assert!(!managed_companion_active_from(
            Some(&exe),
            Some(appdata.as_os_str()),
            None,
            false,
        ));
        // When PiuLink.Host.exe is live, it reports true.
        assert!(managed_companion_active_from(
            Some(&exe),
            Some(appdata.as_os_str()),
            None,
            true,
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn companion_watchdog_backs_off_trips_breaker_and_resets_on_alive() {
        assert_eq!(companion_watchdog_backoff(0), Duration::from_secs(12));
        assert_eq!(companion_watchdog_backoff(1), Duration::from_secs(12));
        assert_eq!(companion_watchdog_backoff(2), Duration::from_secs(24));
        assert_eq!(companion_watchdog_backoff(3), Duration::from_secs(60));
        assert_eq!(companion_watchdog_backoff(4), Duration::from_secs(300));
        assert_eq!(companion_watchdog_backoff(10), Duration::from_secs(300));

        let mut state = CompanionWatchdogState::default();
        assert_eq!(state.record_failure(), Some((1, Duration::from_secs(12))));
        assert_eq!(state.record_failure(), Some((2, Duration::from_secs(24))));
        assert_eq!(state.record_failure(), Some((3, Duration::from_secs(60))));
        assert_eq!(state.record_failure(), Some((4, Duration::from_secs(300))));

        // Successful probe resets backoff and failure count.
        state.record_alive();
        assert_eq!(state.record_failure(), Some((1, Duration::from_secs(12))));

        // Consecutive failures beyond MAX_COMPANION_WATCHDOG_FAILURES trip the breaker.
        for expected in 2..=MAX_COMPANION_WATCHDOG_FAILURES {
            let (attempt, _) = state
                .record_failure()
                .expect("attempt within limit should proceed");
            assert_eq!(attempt, expected);
        }
        assert_eq!(state.record_failure(), None);
    }

    #[test]
    fn orphaned_recovery_restores_physical_topology_before_disabling_owned_vdd_and_refuses_zero_display_disable() {
        use std::cell::RefCell;

        // 1. Companion repair restores physical display -> strict order:
        //    wake -> display_modes::recover_pending -> companion --repair-desktop -> safe_detach -> Action::Disable.
        let trace = RefCell::new(Vec::new());
        let physical_restored = RefCell::new(false);
        let disabled = recover_display_before_disabling_owned_vdd_with(
            "test-recovery",
            true,
            true,
            || trace.borrow_mut().push("wake"),
            || {
                trace.borrow_mut().push("display_modes");
                Ok(())
            },
            || {
                trace.borrow_mut().push("companion_repair");
                *physical_restored.borrow_mut() = true;
                true
            },
            || {
                trace.borrow_mut().push("check_safe_detach");
                *physical_restored.borrow()
            },
            || {
                trace.borrow_mut().push("fallback_ccd_detach");
                true
            },
            || {
                assert!(
                    *physical_restored.borrow(),
                    "must never disable owned VDD while physical display is still detached"
                );
                trace.borrow_mut().push("disable_vdd");
                Ok(())
            },
        );
        assert!(disabled);
        assert_eq!(
            *trace.borrow(),
            vec![
                "wake",
                "display_modes",
                "companion_repair",
                "check_safe_detach",
                "disable_vdd",
            ]
        );

        // 2. Companion binary missing/fails -> pure-CCD fallback detaches VDD to physical before Action::Disable.
        let trace2 = RefCell::new(Vec::new());
        let ccd_restored = RefCell::new(false);
        let disabled2 = recover_display_before_disabling_owned_vdd_with(
            "test-ccd-fallback",
            true,
            true,
            || trace2.borrow_mut().push("wake"),
            || {
                trace2.borrow_mut().push("display_modes");
                Ok(())
            },
            || {
                trace2.borrow_mut().push("companion_repair_failed");
                false
            },
            || {
                trace2.borrow_mut().push("check_safe_detach");
                *ccd_restored.borrow()
            },
            || {
                trace2.borrow_mut().push("fallback_ccd_detach");
                *ccd_restored.borrow_mut() = true;
                true
            },
            || {
                trace2.borrow_mut().push("disable_vdd");
                Ok(())
            },
        );
        assert!(disabled2);
        assert_eq!(
            *trace2.borrow(),
            vec![
                "wake",
                "display_modes",
                "companion_repair_failed",
                "check_safe_detach",
                "fallback_ccd_detach",
                "check_safe_detach",
                "disable_vdd",
            ]
        );

        // 3. Headless / physical monitor still absent (safe_owned_monitor_detach == false):
        //    Action::Disable MUST NOT be called, preventing zero-display black screen!
        let vdd_disabled_called = RefCell::new(false);
        let disabled3 = recover_display_before_disabling_owned_vdd_with(
            "test-headless-guard",
            true,
            true,
            || {},
            || Ok(()),
            || false,
            || false,
            || false,
            || {
                *vdd_disabled_called.borrow_mut() = true;
                Ok(())
            },
        );
        assert!(!disabled3);
        assert!(!*vdd_disabled_called.borrow());
    }
}
