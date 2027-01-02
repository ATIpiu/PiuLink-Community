use super::runtime::{start_or_reuse_web_access_session, HostRuntimeState};
use super::shell::{
    autostart_command_line, clear_legacy_windows_autostart, launch_shell_target,
    pick_files_to_send_dialog, set_windows_autostart, supported_languages, AUTOSTART_VALUE_NAME,
    CLIENT_AUTOSTART_VALUE_NAME,
};
use super::wire::{
    RedactedFileTransferConfig, WireReply, WireRequest, MAX_APPROVAL_LABEL_UTF16,
};
use crate::access_authority::DeviceOutcome;
use crate::diagnostics::HostDiagnosticsService;
use crate::file_transfer::{send_file_to_paired_peers, send_text_to_paired_peers};

fn delivery_message(summary: String, failed: usize) -> String {
    if failed == 0 {
        return summary;
    }
    format!("{summary} {failed} transfer(s) failed. Check the receiver and reconnect the P2P session.")
}
use crate::official_links::{
    VB_CABLE_DOWNLOAD, VIGEMBUS_RELEASES, VIRTUAL_DISPLAY_DRIVER_RELEASES,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

fn lock_state_with_timeout<'a>(
    state: &'a Arc<Mutex<HostRuntimeState>>,
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<std::sync::MutexGuard<'a, HostRuntimeState>, WireReply> {
    let deadline = Instant::now() + timeout;
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err(WireReply::err("Host is shutting down."));
        }
        match state.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err(WireReply::err("Host state lock poisoned."));
            }
            Err(std::sync::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return Err(WireReply::err("Host is busy handling another request."));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

impl HostRuntimeState {
    /// Dispatches a LocalAccess request while releasing the `HostRuntimeState` mutex across
    /// slow OS, service, driver, diagnostics, and network operations so concurrent `status`
    /// and control requests never fail with "Host is busy handling another request."
    pub fn handle_request_unlocked(
        state: &Arc<Mutex<HostRuntimeState>>,
        req: WireRequest,
        lock_timeout: Duration,
        stop: &AtomicBool,
    ) -> WireReply {
        if req.version != 1 {
            return WireReply::err("Unsupported LocalAccess protocol version.");
        }
        match req.command.as_str() {
            "status" => {
                let has_phys = crate::companion::has_active_physical_display();
                let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                    Ok(g) => g,
                    Err(reply) => return reply,
                };
                guard.lock_authority().reload_from_disk();
                guard.cached_has_physical_display = has_phys;
                WireReply::ok(guard.snapshot_state(false, false, None, false))
            }
            "diagnostics" => {
                let config = {
                    let guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.lock_authority().reload_from_disk();
                    guard.config.clone()
                };
                let snapshot = HostDiagnosticsService::new(config).check();
                let has_phys = crate::companion::has_active_physical_display();
                let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                    Ok(g) => g,
                    Err(reply) => return reply,
                };
                guard.cached_has_physical_display = has_phys;
                let mut reply = WireReply::ok(guard.snapshot_state(false, false, None, false));
                reply.diagnostics = Some(snapshot);
                reply
            }
            "virtualDevices" => {
                let vdev_mgr = {
                    let guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.lock_authority().reload_from_disk();
                    guard.virtual_devices.clone()
                };
                let vdev = vdev_mgr.probe();
                let has_phys = crate::companion::has_active_physical_display();
                let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                    Ok(g) => g,
                    Err(reply) => return reply,
                };
                guard.cached_vdev = vdev.clone();
                guard.cached_has_physical_display = has_phys;
                let mut reply = WireReply::ok(guard.snapshot_state(false, false, None, false));
                reply.virtual_devices = Some(vdev);
                reply
            }
            "sendFiles" => {
                let Some(paths) = req.send_files.as_ref().filter(|p| !p.is_empty()).cloned() else {
                    return WireReply::err("Missing sendFiles.");
                };
                let (ft, root_dir) = {
                    let guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.lock_authority().reload_from_disk();
                    (guard.file_transfer.clone(), guard.config.root_dir.clone())
                };
                let mut sent_total = 0usize;
                let mut staged_total = 0usize;
                let mut failed = 0usize;
                for raw in &paths {
                    let path = std::path::Path::new(raw);
                    if !path.is_file() {
                        return WireReply::err(format!("File not found: {}", path.display()));
                    }
                    let (sent, errors) = send_file_to_paired_peers(&ft, &root_dir, path);
                    failed += errors.len();
                    if sent > 0 {
                        sent_total += 1;
                    } else {
                        match ft.stage_file(path) {
                            Ok(_) => staged_total += 1,
                            Err(err) => return WireReply::err(err.to_string()),
                        }
                    }
                }
                let guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                    Ok(g) => g,
                    Err(reply) => return reply,
                };
                WireReply::ok_with_message(
                    guard.snapshot_state(false, false, None, false),
                    delivery_message(format!("Sent {sent_total} file(s), staged {staged_total} file(s)."), failed),
                )
            }
            "sendSharedText" => {
                let Some(id_str) = req.shared_text_id.as_deref() else {
                    return WireReply::err("Missing sharedTextId.");
                };
                let Ok(id) = Uuid::parse_str(id_str) else {
                    return WireReply::err("Invalid sharedTextId.");
                };
                let (ft, root_dir) = {
                    let guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.lock_authority().reload_from_disk();
                    (guard.file_transfer.clone(), guard.config.root_dir.clone())
                };
                let text = match crate::shared_text::read_shared_text(id) {
                    Ok(t) => t,
                    Err(err) => return WireReply::err(err.to_string()),
                };
                let file_name = format!("piulink-shared-text-{}.txt", id.simple());
                let (sent, errors) = send_text_to_paired_peers(&ft, &root_dir, &file_name, &text);
                let msg = if sent > 0 {
                    crate::shared_text::delete_shared_text(id);
                    format!("Sent shared text ({} bytes) to {sent} peer(s).", text.len())
                } else {
                    format!(
                        "Loaded shared text ({} bytes); retained until a paired peer is available.",
                        text.len()
                    )
                };
                let guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                    Ok(g) => g,
                    Err(reply) => return reply,
                };
                WireReply::ok_with_message(guard.snapshot_state(false, false, None, false), delivery_message(msg, errors.len()))
            }
            "hostAction" => {
                let action = req.action_name.as_deref().unwrap_or_default();
                let is_slow_action = matches!(
                    action,
                    "refreshStatus"
                        | "start"
                        | "stop"
                        | "restart"
                        | "restartEngine"
                        | "repairDesktop"
                        | "recoverWindows"
                        | "endStream"
                        | "disconnectStream"
                        | "createVdd"
                        | "disableVdd"
                        | "wingetVdd"
                        | "installMic"
                        | "installSpeaker"
                        | "enableSsh"
                        | "disableSsh"
                        | "openWebAccess"
                );
                if !is_slow_action {
                    let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    return guard.handle_request(req);
                }
                Self::handle_slow_host_action_unlocked(state, req, lock_timeout, stop)
            }
            _ => {
                let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                    Ok(g) => g,
                    Err(reply) => return reply,
                };
                guard.handle_request(req)
            }
        }
    }

    fn handle_slow_host_action_unlocked(
        state: &Arc<Mutex<HostRuntimeState>>,
        req: WireRequest,
        lock_timeout: Duration,
        stop: &AtomicBool,
    ) -> WireReply {
        let action = req.action_name.as_deref().unwrap_or_default().to_string();
        let is_privileged = matches!(
            action.as_str(),
            "enableSsh"
                | "disableSsh"
                | "disableVdd"
                | "wingetVdd"
                | "createVdd"
                | "installMic"
                | "installSpeaker"
                | "endStream"
                | "disconnectStream"
                | "repairDesktop"
                | "recoverWindows"
        );
        let (allow_shell, config, recovery, vdev_mgr, ssh_mgr, host_fp, web_slot, rv_servers) = {
            let guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                Ok(g) => g,
                Err(reply) => return reply,
            };
            guard.lock_authority().reload_from_disk();
            if is_privileged {
                if let Err(err) = guard.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
            }
            let (host_fp, rv_servers) = {
                let auth = guard.lock_authority();
                (auth.host_fingerprint().to_string(), auth.rendezvous_servers())
            };
            (
                guard.allow_shell_launch,
                guard.config.clone(),
                guard.recovery.clone(),
                guard.virtual_devices.clone(),
                guard.ssh.clone(),
                host_fp,
                guard.web_access_session.clone(),
                rv_servers,
            )
        };

        let admin_port = config.derived_ports().admin;
        match action.as_str() {
            "refreshStatus" => {
                let vdev = vdev_mgr.probe();
                let has_phys = crate::companion::has_active_physical_display();
                let ssh = ssh_mgr.probe_status();
                let (ts_ready, ts_ip) = Self::probe_tailscale_status();
                let active_streams = if allow_shell {
                    crate::stream_admin::get_stream_state_on_port(admin_port, Some(host_fp.as_str()))
                        .map(|st| st.active_streams)
                        .unwrap_or(0)
                } else {
                    0
                };
                let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                    Ok(g) => g,
                    Err(reply) => return reply,
                };
                guard.cached_vdev = vdev;
                guard.cached_has_physical_display = has_phys;
                guard.cached_ssh = ssh;
                guard.cached_tailscale_ready = ts_ready;
                guard.cached_tailscale_ip = ts_ip;
                if allow_shell {
                    guard.active_stream_count = active_streams;
                }
                WireReply::ok_with_message(
                    guard.snapshot_state(false, false, None, false),
                    "Host status refreshed.",
                )
            }
            "start" => {
                let mut active_streams = None;
                if allow_shell {
                    let port = config.get_configured_http_port();
                    if let Err(err) = crate::service_control::start_service_with_fallback(
                        crate::service_control::RUST_STREAM_SERVICE_NAME,
                        Some(port),
                    ) {
                        return WireReply::err(format!("Failed to start streaming service: {err}"));
                    }
                    active_streams = Some(
                        crate::stream_admin::get_stream_state_on_port(
                            admin_port,
                            Some(host_fp.as_str()),
                        )
                        .map(|st| st.active_streams)
                        .unwrap_or(0),
                    );
                }
                let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                    Ok(g) => g,
                    Err(reply) => return reply,
                };
                if let Some(count) = active_streams {
                    guard.active_stream_count = count;
                }
                WireReply::ok_with_message(
                    guard.snapshot_state(false, false, None, false),
                    "Streaming service started.",
                )
            }
            "stop" => {
                if allow_shell {
                    if let Err(err) = crate::service_control::stop_service_with_fallback(
                        crate::service_control::RUST_STREAM_SERVICE_NAME,
                    ) {
                        return WireReply::err(format!("Failed to stop streaming service: {err}"));
                    }
                }
                let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                    Ok(g) => g,
                    Err(reply) => return reply,
                };
                if allow_shell {
                    guard.active_stream_count = 0;
                }
                WireReply::ok_with_message(
                    guard.snapshot_state(false, false, None, false),
                    "Streaming service stopped.",
                )
            }
            "restart" | "restartEngine" => {
                let mut active_streams = None;
                if allow_shell {
                    let port = config.get_configured_http_port();
                    if let Err(err) = crate::service_control::restart_service_with_fallback(
                        crate::service_control::RUST_STREAM_SERVICE_NAME,
                        Some(port),
                    ) {
                        return WireReply::err(format!(
                            "Failed to restart streaming service: {err}"
                        ));
                    }
                    active_streams = Some(
                        crate::stream_admin::get_stream_state_on_port(
                            admin_port,
                            Some(host_fp.as_str()),
                        )
                        .map(|st| st.active_streams)
                        .unwrap_or(0),
                    );
                }
                let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                    Ok(g) => g,
                    Err(reply) => return reply,
                };
                if let Some(count) = active_streams {
                    guard.active_stream_count = count;
                }
                WireReply::ok_with_message(
                    guard.snapshot_state(false, false, None, false),
                    "Streaming service restarted.",
                )
            }
            "repairDesktop" => match recovery.repair_desktop() {
                Ok(report) if report.succeeded => {
                    let has_phys = crate::companion::has_active_physical_display();
                    let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.cached_has_physical_display = has_phys;
                    WireReply::ok_with_message(
                        guard.snapshot_state(false, false, None, false),
                        report.message,
                    )
                }
                Ok(report) => WireReply::err(report.message),
                Err(err) => WireReply::err(err.to_string()),
            },
            "recoverWindows" => {
                let report = match recovery.repair_desktop() {
                    Ok(report) => report,
                    Err(err) => return WireReply::err(err.to_string()),
                };
                if !report.succeeded {
                    return WireReply::err(report.message);
                }
                let msg = if allow_shell && !report.had_pending_journal {
                    let moved = crate::display_topology::gather_windows_to_primary();
                    format!("Recovered {moved} window(s) onto the primary display.")
                } else {
                    report.message
                };
                let has_phys = crate::companion::has_active_physical_display();
                let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                    Ok(g) => g,
                    Err(reply) => return reply,
                };
                guard.cached_has_physical_display = has_phys;
                WireReply::ok_with_message(guard.snapshot_state(false, false, None, false), msg)
            }
            "endStream" | "disconnectStream" => {
                let (new_count, result) = if allow_shell {
                    match crate::stream_admin::close_active_app(Some(admin_port), None) {
                        Ok(_) => (0u32, Ok("Streaming session disconnected.".to_string())),
                        Err(err) => {
                            let count =
                                crate::stream_admin::get_stream_state_on_port(admin_port, None)
                                    .map(|s| s.active_streams)
                                    .unwrap_or(0);
                            if count == 0 {
                                (
                                    0u32,
                                    Ok("No active streaming session to disconnect.".to_string()),
                                )
                            } else {
                                (
                                    count,
                                    Err(format!("Failed to disconnect streaming session: {err}")),
                                )
                            }
                        }
                    }
                } else {
                    (0u32, Ok("Streaming session disconnected.".to_string()))
                };
                let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                    Ok(g) => g,
                    Err(reply) => return reply,
                };
                guard.active_stream_count = new_count;
                match result {
                    Ok(msg) => WireReply::ok_with_message(
                        guard.snapshot_state(false, false, None, false),
                        msg,
                    ),
                    Err(err) => WireReply::err(err),
                }
            }
            "createVdd" => {
                if allow_shell {
                    let req_id = Uuid::new_v4().to_string();
                    let enabled_via_service =
                        crate::stream_admin::virtual_display_enable(None, &req_id, &host_fp)
                            .is_ok_and(|s| s.enabled);
                    let enable_err = if !enabled_via_service {
                        crate::virtual_devices::set_vdd_enabled_elevated(true).err()
                    } else {
                        None
                    };
                    let probed = vdev_mgr.probe();
                    let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.cached_vdev = probed;
                    if let Some(err) = enable_err {
                        return WireReply::err(format!("Failed to enable virtual display: {err}"));
                    }
                    let msg = format!(
                        "Virtual display enabled (live status: {}).",
                        guard.cached_vdev.vdd_status
                    );
                    WireReply::ok_with_message(guard.snapshot_state(false, false, None, false), msg)
                } else {
                    let probed = vdev_mgr.probe();
                    let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.cached_vdev = probed;
                    let msg = if guard.cached_vdev.vdd_installed {
                        format!(
                            "Virtual display driver detected; toggling active state requires elevated driver control (live status: {}).",
                            guard.cached_vdev.vdd_status
                        )
                    } else {
                        format!(
                            "Virtual display driver is not installed; install MttVDD first (live status: {}).",
                            guard.cached_vdev.vdd_status
                        )
                    };
                    WireReply::ok_with_message(guard.snapshot_state(false, false, None, false), msg)
                }
            }
            "disableVdd" => {
                if allow_shell {
                    let disabled_via_service =
                        crate::stream_admin::virtual_display_disable(None)
                            .is_ok_and(|s| !s.enabled);
                    let disable_err = if !disabled_via_service {
                        crate::virtual_devices::set_vdd_enabled_elevated(false).err()
                    } else {
                        None
                    };
                    let probed = vdev_mgr.probe();
                    let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.cached_vdev = probed;
                    if let Some(err) = disable_err {
                        return WireReply::err(format!("Failed to disable virtual display: {err}"));
                    }
                    guard.preferences.exclusive_display = false;
                    if let Err(err) = guard.config.save_preferences(&guard.preferences) {
                        return WireReply::err(format!(
                            "Virtual display disabled, but failed to save preference: {err}"
                        ));
                    }
                    let msg = format!(
                        "Virtual display disabled (live status: {}).",
                        guard.cached_vdev.vdd_status
                    );
                    WireReply::ok_with_message(guard.snapshot_state(false, false, None, false), msg)
                } else {
                    let probed = vdev_mgr.probe();
                    let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.cached_vdev = probed;
                    WireReply::err(format!(
                        "Disabling virtual display requires elevated driver control (live status: {}).",
                        guard.cached_vdev.vdd_status
                    ))
                }
            }
            "wingetVdd" => {
                if allow_shell {
                    let has_display_package = vdev_mgr.has_display_package();
                    let mut direct_err: Option<String> = None;
                    let mut vdev_now = if has_display_package {
                        if let Err(err) =
                            vdev_mgr.dispatch_flag_with_os("--msi-install-display", true)
                        {
                            direct_err = Some(err.to_string());
                        }
                        vdev_mgr.probe()
                    } else {
                        vdev_mgr.probe()
                    };
                    let mut install_err: Option<String> = None;
                    if !vdev_now.vdd_installed {
                        if has_display_package {
                            let elevated = match std::env::current_exe() {
                                Ok(exe) => crate::virtual_devices::run_elevated_executable(
                                    &exe,
                                    "--msi-install-display",
                                    exe.parent(),
                                    true,
                                ),
                                Err(err) => {
                                    Err(anyhow::anyhow!("resolve current executable failed: {err}"))
                                }
                            };
                            vdev_now = vdev_mgr.probe();
                            match elevated {
                                Ok(0) => {
                                    if !vdev_now.vdd_installed {
                                        let detail = direct_err
                                            .map(|first| format!(" (direct attempt: {first})"))
                                            .unwrap_or_default();
                                        install_err = Some(format!(
                                            "Virtual display driver installation did not register a compatible device (live status: {}){detail}.",
                                            vdev_now.vdd_status
                                        ));
                                    }
                                }
                                Ok(code) => {
                                    let detail = direct_err
                                        .map(|first| format!(" (direct attempt: {first})"))
                                        .unwrap_or_default();
                                    install_err = Some(format!(
                                        "Virtual display driver installation failed with elevation exit {code}{detail}."
                                    ));
                                }
                                Err(err) => {
                                    let detail = direct_err
                                        .map(|first| format!(" (direct attempt: {first})"))
                                        .unwrap_or_default();
                                    install_err = Some(format!(
                                        "Virtual display driver installation failed: {err}{detail}"
                                    ));
                                }
                            }
                        } else if let Err(err) = crate::virtual_devices::install_vdd_from_winget() {
                            vdev_now = vdev_mgr.probe();
                            install_err = Some(format!("{err}"));
                        } else {
                            vdev_now = vdev_mgr.probe();
                        }
                    }
                    let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.cached_vdev = vdev_now;
                    if let Some(err) = install_err {
                        return WireReply::err(err);
                    }
                    let msg = format!(
                        "虚拟显示器驱动已就绪（当前状态：{}）。",
                        guard.cached_vdev.vdd_status
                    );
                    WireReply::ok_with_message(guard.snapshot_state(false, false, None, false), msg)
                } else {
                    let probed = vdev_mgr.probe();
                    let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.cached_vdev = probed;
                    WireReply::err(format!(
                        "Installing Virtual Display Driver requires elevated shell launch (live status: {}).",
                        guard.cached_vdev.vdd_status
                    ))
                }
            }
            "installMic" => {
                if allow_shell {
                    let mut guided_msg = None;
                    let mut install_err = None;
                    if vdev_mgr.has_mic_package() {
                        let direct =
                            vdev_mgr.dispatch_flag_with_os("--msi-install-microphone", true);
                        if let Err(first_err) = direct {
                            let elevated = std::env::current_exe().ok().and_then(|exe| {
                                crate::virtual_devices::run_elevated_executable(
                                    &exe,
                                    "--msi-install-microphone",
                                    exe.parent(),
                                    true,
                                )
                                .ok()
                            });
                            if elevated != Some(0) {
                                install_err = Some(format!(
                                    "Virtual microphone installation failed: {first_err}"
                                ));
                            }
                        }
                    } else {
                        match crate::virtual_devices::install_virtual_microphone_guided() {
                            Ok(msg) => guided_msg = Some(msg),
                            Err(err) => install_err = Some(format!("{err}")),
                        }
                    }
                    let probed = vdev_mgr.probe();
                    let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.cached_vdev = probed;
                    if let Some(err) = install_err {
                        return WireReply::err(err);
                    }
                    let msg = guided_msg.unwrap_or_else(|| {
                        format!(
                            "虚拟麦克风安装完成（当前状态：{}）。",
                            guard.cached_vdev.mic_status
                        )
                    });
                    WireReply::ok_with_message(guard.snapshot_state(false, false, None, false), msg)
                } else {
                    let probed = vdev_mgr.probe();
                    let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.cached_vdev = probed;
                    WireReply::err(format!(
                        "Virtual microphone setup requires elevated driver installation (live status: {}).",
                        guard.cached_vdev.mic_status
                    ))
                }
            }
            "installSpeaker" => {
                if allow_shell {
                    let mut guided_msg = None;
                    let mut install_err = None;
                    if vdev_mgr.has_speaker_package() {
                        let direct =
                            vdev_mgr.dispatch_flag_with_os("--msi-install-speaker", true);
                        if let Err(first_err) = direct {
                            let elevated = std::env::current_exe().ok().and_then(|exe| {
                                crate::virtual_devices::run_elevated_executable(
                                    &exe,
                                    "--msi-install-speaker",
                                    exe.parent(),
                                    true,
                                )
                                .ok()
                            });
                            if elevated != Some(0) {
                                install_err = Some(format!(
                                    "Virtual speaker installation failed: {first_err}"
                                ));
                            }
                        }
                    } else {
                        match crate::virtual_devices::install_virtual_microphone_guided() {
                            Ok(msg) => guided_msg = Some(msg),
                            Err(err) => install_err = Some(format!("{err}")),
                        }
                    }
                    let probed = vdev_mgr.probe();
                    let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.cached_vdev = probed;
                    if let Some(err) = install_err {
                        return WireReply::err(err);
                    }
                    let msg = guided_msg.unwrap_or_else(|| {
                        format!(
                            "虚拟扬声器安装完成（当前状态：{}）。",
                            guard.cached_vdev.speaker_status
                        )
                    });
                    WireReply::ok_with_message(guard.snapshot_state(false, false, None, false), msg)
                } else {
                    let probed = vdev_mgr.probe();
                    let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.cached_vdev = probed;
                    WireReply::err(format!(
                        "Virtual speaker setup requires elevated driver installation (live status: {}).",
                        guard.cached_vdev.speaker_status
                    ))
                }
            }
            "enableSsh" | "disableSsh" => {
                let enable = action == "enableSsh";
                if allow_shell {
                    let ssh_err = crate::ssh::set_openssh_enabled(enable).err();
                    let probed = ssh_mgr.probe_status();
                    let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.cached_ssh = probed;
                    if let Some(err) = ssh_err {
                        let verb = if enable { "enable" } else { "disable" };
                        return WireReply::err(format!(
                            "Failed to {verb} OpenSSH Server: {err}"
                        ));
                    }
                    let verb_past = if enable { "enabled" } else { "disabled" };
                    let msg = format!(
                        "OpenSSH Server {verb_past} (live status: {}).",
                        guard.cached_ssh.status
                    );
                    WireReply::ok_with_message(guard.snapshot_state(false, false, None, false), msg)
                } else {
                    let probed = ssh_mgr.probe_status();
                    let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                        Ok(g) => g,
                        Err(reply) => return reply,
                    };
                    guard.cached_ssh = probed;
                    WireReply::err(format!(
                        "OpenSSH service control requires elevated SCM privileges (live status: {}).",
                        guard.cached_ssh.status
                    ))
                }
            }
            "openWebAccess" => {
                if !allow_shell {
                    let service = super::runtime::select_web_access_service_url(&rv_servers);
                    return WireReply::err(format!(
                        "Opening Web Access requires an interactive shell session (service: {service})."
                    ));
                }
                let ready_url = match start_or_reuse_web_access_session(&web_slot, &rv_servers) {
                    Ok(url) => url,
                    Err(err) => return WireReply::err(err),
                };
                let _ = crate::clipboard::set_clipboard_text(&ready_url);
                if let Err(err) = launch_shell_target(&ready_url) {
                    return WireReply::err(format!("Failed to open Web Access URL: {err}"));
                }
                let guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                    Ok(g) => g,
                    Err(reply) => return reply,
                };
                WireReply::ok_with_message(
                    guard.snapshot_state(false, false, None, false),
                    format!("网页免安装访问链接已复制到剪贴板并在浏览器打开：{ready_url}"),
                )
            }
            _ => {
                let mut guard = match lock_state_with_timeout(state, lock_timeout, stop) {
                    Ok(g) => g,
                    Err(reply) => return reply,
                };
                guard.handle_request(req)
            }
        }
    }

    fn revoke_active_sessions(&mut self, peer_fingerprint: Option<&str>) {
        if peer_fingerprint.is_none() {
            let _ = self.file_transfer.rotate_token();
            if let Some(web) = self
                .web_access_session
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                web.close();
            }
        }
        if self.allow_shell_launch {
            let admin_port = self.config.derived_ports().admin;
            let _ = crate::stream_admin::close_active_app(Some(admin_port), None);
        }
        self.active_stream_count = 0;
        if let Some(cb) = self.on_session_revoked.as_ref() {
            cb(peer_fingerprint);
        }
    }

    pub fn handle_request(&mut self, req: WireRequest) -> WireReply {
        if req.version != 1 {
            return WireReply::err("Unsupported LocalAccess protocol version.");
        }
        self.lock_authority().reload_from_disk();

        match req.command.as_str() {
            "status" => {
                self.cached_has_physical_display = crate::companion::has_active_physical_display();
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "rotateTempPassword" => {
                self.lock_authority().rotate_temp_password();
                self.revoke_active_sessions(None);
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "setTempPassword" => {
                let Some(new_pwd) = req
                    .new_password
                    .as_deref()
                    .or(req.password.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return WireReply::err("请输入新的临时密码（4-32 位）。");
                };
                let set_res = self.lock_authority().set_temp_password(new_pwd);
                match set_res {
                    Ok(_) => {
                        self.revoke_active_sessions(None);
                        WireReply::ok(self.snapshot_state(false, false, None, false))
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "setTempPasswordRotation" => {
                let Some(mode_raw) = req.temp_password_rotation_mode.as_deref() else {
                    return WireReply::err("缺少临时密码切换策略参数。");
                };
                let Some(mode) = crate::access_authority::TempPasswordRotationMode::parse(mode_raw)
                else {
                    return WireReply::err("无效的临时密码切换策略。");
                };
                match self
                    .lock_authority()
                    .set_temp_password_rotation(mode, req.temp_password_rotation_minutes)
                {
                    Ok(()) => WireReply::ok(self.snapshot_state(false, false, None, false)),
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "revealPassword" => {
                if !self.lock_authority().has_password() {
                    return WireReply::err("No host password is configured.");
                }
                if self.active_stream_count > 0 {
                    return WireReply::err(
                        "Cannot reveal host password while a remote streaming session is active.",
                    );
                }
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                if self.lock_authority().reveal_password().is_none() {
                    return WireReply::err(
                        "Host password is not available in plaintext; set a new password to change it.",
                    );
                }
                WireReply::ok(self.snapshot_state(false, false, None, true))
            }
            "language" => WireReply::ok(self.snapshot_state(true, false, None, false)),
            "setLanguage" => {
                let Some(code) = req.language_code.as_deref() else {
                    return WireReply::err("Missing languageCode.");
                };
                let Some(canonical) = supported_languages()
                    .into_iter()
                    .find(|opt| opt.code.eq_ignore_ascii_case(code))
                else {
                    return WireReply::err("Unsupported language code.");
                };
                self.preferences.language = canonical.code;
                if let Err(err) = self.config.save_preferences(&self.preferences) {
                    return WireReply::err(format!("Failed to save language: {err}"));
                }
                WireReply::ok(self.snapshot_state(true, false, None, false))
            }
            "devices" => WireReply::ok(self.snapshot_state(false, true, None, false)),
            "registerDevice" => {
                let Some(fp) = req.device_fingerprint.as_deref() else {
                    return WireReply::err("Missing deviceFingerprint.");
                };
                let name = req.name.as_deref().unwrap_or("Remote Device");
                let trusted = req.device_trusted.unwrap_or(false);
                if trusted {
                    if let Err(err) =
                        self.require_verified_password(req.password.as_deref())
                    {
                        return WireReply::err(err);
                    }
                }
                if let Err(err) = self.lock_authority().register_device(fp, name, trusted) {
                    return WireReply::err(err.to_string());
                }
                WireReply::ok(self.snapshot_state(
                    false,
                    true,
                    Some(DeviceOutcome::Changed),
                    false,
                ))
            }
            "trustDevice" | "revokeDeviceTrust" | "removeDevice" => {
                if req.command == "trustDevice" {
                    if let Err(err) =
                        self.require_verified_password(req.password.as_deref())
                    {
                        return WireReply::err(err);
                    }
                } else if let Err(err) =
                    self.verify_optional_local_password(req.password.as_deref())
                {
                    return WireReply::err(err);
                }
                let Some(fp) = req.device_fingerprint.as_deref() else {
                    return WireReply::err("Missing deviceFingerprint.");
                };
                let outcome = {
                    let mut auth = self.lock_authority();
                    match req.command.as_str() {
                        "trustDevice" => auth.trust_device(fp, true),
                        "revokeDeviceTrust" => auth.trust_device(fp, false),
                        "removeDevice" => auth.remove_device(fp),
                        _ => unreachable!(),
                    }
                };
                match outcome {
                    Ok(out) => {
                        if matches!(req.command.as_str(), "revokeDeviceTrust" | "removeDevice") {
                            self.revoke_active_sessions(Some(fp));
                            if self.ssh.revoke_device_keys(fp).is_err() {
                                return WireReply::err("Device revoked. Check SSH key cleanup.");
                            }
                        }
                        WireReply::ok(self.snapshot_state(false, true, Some(out), false))
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "setPublic" => {
                let Some(enabled) = req.public_enabled else {
                    return WireReply::err("Missing publicEnabled.");
                };
                if enabled {
                    if let Err(err) =
                        self.require_password_for_remote_exposure(req.password.as_deref())
                    {
                        return WireReply::err(err);
                    }
                } else if let Err(err) =
                    self.verify_optional_local_password(req.password.as_deref())
                {
                    return WireReply::err(err);
                }
                self.preferences.public_enabled = enabled;
                if let Err(err) = self.config.save_preferences(&self.preferences) {
                    return WireReply::err(err.to_string());
                }
                if !enabled {
                    self.sync_invite_bridge();
                }
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "setPassword" => {
                let Some(new_pwd) = req.new_password.as_deref() else {
                    return WireReply::err("Missing newPassword.");
                };
                let cur_pwd = req.password.as_deref().filter(|p| !p.is_empty());
                let revoked_before = if cur_pwd.is_none() && self.active_stream_count > 0 {
                    // Disconnect active remote sessions before performing a passwordless local reset.
                    self.revoke_active_sessions(None);
                    true
                } else {
                    false
                };
                let res = {
                    let mut auth = self.lock_authority();
                    match cur_pwd {
                        Some(cur) => auth.set_password(Some(cur), new_pwd),
                        None => auth.set_password_local(new_pwd),
                    }
                };
                if let Err(err) = res {
                    return WireReply::err(err.to_string());
                }
                // Preserve an explicit opt-out across password changes.
                if self.preferences.public_enabled {
                    let mut auth = self.lock_authority();
                    if !auth.invite_enabled() {
                        let _ = auth.enable_invite();
                    }
                }
                self.sync_invite_bridge();
                // Resetting or changing the host password must disconnect all active
                // streaming, file-transfer, and terminal sessions immediately.
                if !revoked_before {
                    self.revoke_active_sessions(None);
                }
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "clearPassword" => {
                {
                    let mut auth = self.lock_authority();
                    if let Err(err) = auth.clear_password(req.password.as_deref()) {
                        return WireReply::err(err.to_string());
                    }
                    let _ = auth.disable_invite();
                }
                self.sync_invite_bridge();
                if self.preferences.public_enabled {
                    self.preferences.public_enabled = false;
                    if let Err(err) = self.config.save_preferences(&self.preferences) {
                        return WireReply::err(err.to_string());
                    }
                }
                self.revoke_active_sessions(None);
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "setHostPort" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                let port = req.host_port.filter(|p| *p != 0);
                if let Err(err) = self.config.set_configured_http_port(port) {
                    return WireReply::err(err.to_string());
                }
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "setHostPref" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                let (Some(name), Some(value)) = (req.pref_name.as_deref(), req.pref_value) else {
                    return WireReply::err("Missing prefName or prefValue.");
                };
                match name {
                    "autoStart" => {
                        if self.allow_registry_autostart {
                            let cmd = autostart_command_line();
                            if let Err(err) =
                                set_windows_autostart(AUTOSTART_VALUE_NAME, value, &cmd)
                            {
                                return WireReply::err(format!(
                                    "Failed to update Windows startup entry: {err}"
                                ));
                            }
                            clear_legacy_windows_autostart();
                            if !value {
                                let _ = set_windows_autostart(CLIENT_AUTOSTART_VALUE_NAME, false, "");
                            }
                            if let Err(err) =
                                crate::service_control::set_service_start_type_with_fallback(
                                    crate::service_control::RUST_STREAM_SERVICE_NAME,
                                    value,
                                )
                            {
                                return WireReply::err(format!(
                                    "Failed to update Windows service startup type ({}): {err}",
                                    crate::service_control::RUST_STREAM_SERVICE_NAME
                                ));
                            }
                            if value {
                                let snap = crate::service_control::query_service_status(
                                    crate::service_control::RUST_STREAM_SERVICE_NAME,
                                );
                                if snap.installed
                                    && snap.state == crate::service_control::ServiceRunState::Stopped
                                {
                                    let port = self.config.get_configured_http_port();
                                    let _ = crate::service_control::start_service_with_fallback(
                                        crate::service_control::RUST_STREAM_SERVICE_NAME,
                                        Some(port),
                                    );
                                }
                            }
                        }
                        self.preferences.auto_start = value;
                    }
                    "silentStart" => {
                        self.preferences.silent_start = value;
                        if self.allow_registry_autostart && self.preferences.auto_start {
                            let cmd = autostart_command_line();
                            if let Err(err) =
                                set_windows_autostart(AUTOSTART_VALUE_NAME, true, &cmd)
                            {
                                return WireReply::err(format!(
                                    "Failed to refresh Windows startup entry: {err}"
                                ));
                            }
                        }
                    }
                    "recoverWindows" => self.preferences.recover_windows = value,
                    "sessionGuardian" => self.preferences.session_guardian = value,
                    "autoUnlockEnabled" | "autoUnlockAgent" => {
                        self.preferences.auto_unlock_enabled = value;
                    }
                    "exclusiveDisplay" => {
                        self.preferences.exclusive_display = value;
                    }
                    "smartDisplay" => {
                        self.preferences.smart_display = value;
                    }
                    "staticLowHz" => {
                        self.preferences.static_low_hz = value;
                    }
                    other => return WireReply::err(format!("Unknown preference: {other}")),
                }
                if let Err(err) = self.config.save_preferences(&self.preferences) {
                    return WireReply::err(err.to_string());
                }
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "enableInvite" => {
                if let Err(err) =
                    self.require_password_for_remote_exposure(req.password.as_deref())
                {
                    return WireReply::err(err);
                }
                let res = self.lock_authority().enable_invite();
                match res {
                    Ok(_) => {
                        self.sync_invite_bridge();
                        WireReply::ok(self.snapshot_state(false, false, None, false))
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "rotateInvite" => {
                if let Err(err) =
                    self.require_password_for_remote_exposure(req.password.as_deref())
                {
                    return WireReply::err(err);
                }
                let res = self.lock_authority().rotate_invite();
                match res {
                    Ok(_) => {
                        self.sync_invite_bridge();
                        WireReply::ok(self.snapshot_state(false, false, None, false))
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "disableInvite" => {
                let res = self.lock_authority().disable_invite();
                match res {
                    Ok(()) => {
                        self.sync_invite_bridge();
                        WireReply::ok(self.snapshot_state(false, false, None, false))
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "setRendezvousServers" => {
                let servers = req.rendezvous_servers.unwrap_or_default();
                let res = self.lock_authority().set_rendezvous_servers(servers);
                match res {
                    Ok(_) => {
                        self.sync_invite_bridge();
                        WireReply::ok(self.snapshot_state(false, false, None, false))
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "createApproval" => {
                let raw_label = req
                    .approval_label
                    .as_deref()
                    .or(req.name.as_deref())
                    .unwrap_or("Incoming Device Request");
                let label = raw_label.trim();
                if label.is_empty()
                    || label.encode_utf16().count() > MAX_APPROVAL_LABEL_UTF16
                    || label.chars().any(char::is_control)
                {
                    return WireReply::err(
                        "Invalid approval label (must be 1..=140 UTF-16 code units without control characters).",
                    );
                }
                self.lock_authority().set_pending_approval(label);
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "approve" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                let Some(id_str) = req.approval.as_deref() else {
                    return WireReply::err("Missing approval id.");
                };
                let Ok(id) = Uuid::parse_str(id_str) else {
                    return WireReply::err("Invalid approval id.");
                };
                if !self.lock_authority().approve(id) {
                    return WireReply::err("No matching pending approval.");
                }
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "rejectApproval" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                let Some(id_str) = req.approval.as_deref() else {
                    return WireReply::err("Missing approval id.");
                };
                let Ok(id) = Uuid::parse_str(id_str) else {
                    return WireReply::err("Invalid approval id.");
                };
                if !self.lock_authority().reject_approval(id) {
                    return WireReply::err("No matching pending approval.");
                }
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "virtualDevices" => {
                let vdev = self.virtual_devices.probe();
                self.cached_vdev = vdev.clone();
                self.cached_has_physical_display = crate::companion::has_active_physical_display();
                let mut reply = WireReply::ok(self.snapshot_state(false, false, None, false));
                reply.virtual_devices = Some(vdev);
                reply
            }
            "sshKeys" => match self.ssh.list_keys() {
                Ok(keys) => {
                    let mut reply = WireReply::ok(self.snapshot_state(false, false, None, false));
                    reply.ssh_keys = Some(keys);
                    reply
                }
                Err(err) => WireReply::err(err.to_string()),
            },
            "addSshKey" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                let Some(key) = req.ssh_key.as_deref() else {
                    return WireReply::err("Missing sshKey.");
                };
                if let Err(err) = self.ssh.add_key(key) {
                    return WireReply::err(err.to_string());
                }
                match self.ssh.list_keys() {
                    Ok(keys) => {
                        let mut reply =
                            WireReply::ok(self.snapshot_state(false, false, None, false));
                        reply.ssh_keys = Some(keys);
                        reply
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "removeSshKey" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                let Some(key) = req.ssh_key.as_deref() else {
                    return WireReply::err("Missing sshKey.");
                };
                match self.ssh.remove_key(key) {
                    Ok(true) => match self.ssh.list_keys() {
                        Ok(keys) => {
                            let mut reply =
                                WireReply::ok(self.snapshot_state(false, false, None, false));
                            reply.ssh_keys = Some(keys);
                            reply
                        }
                        Err(err) => WireReply::err(err.to_string()),
                    },
                    Ok(false) => WireReply::err("SSH key not found."),
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "fileTransferConfig" => match self.file_transfer.load_or_create() {
                Ok(cfg) => {
                    let staged = self.file_transfer.list_staged_files().unwrap_or_default();
                    let mut reply = WireReply::ok(self.snapshot_state(false, false, None, false));
                    reply.file_transfer = Some(RedactedFileTransferConfig::from(&cfg));
                    reply.staged_files = Some(staged);
                    reply
                }
                Err(err) => WireReply::err(err.to_string()),
            },
            "setFileInbox" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                let Some(dir) = req.file_inbox.as_deref() else {
                    return WireReply::err("Missing fileInbox.");
                };
                match self.file_transfer.set_inbox_dir(&PathBuf::from(dir)) {
                    Ok(cfg) => {
                        self.preferences.file_inbox = cfg.inbox_dir.clone();
                        if let Err(err) = self.config.save_preferences(&self.preferences) {
                            return WireReply::err(format!(
                                "Updated file transfer inbox, but failed to persist preference: {err}"
                            ));
                        }
                        let mut reply =
                            WireReply::ok(self.snapshot_state(false, false, None, false));
                        reply.file_transfer = Some(RedactedFileTransferConfig::from(&cfg));
                        reply
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "rotateFileToken" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                match self.file_transfer.rotate_token() {
                    Ok(cfg) => {
                        let mut reply =
                            WireReply::ok(self.snapshot_state(false, false, None, false));
                        reply.file_transfer = Some(RedactedFileTransferConfig::from(&cfg));
                        reply
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "sendFiles" => {
                let Some(paths) = req.send_files.as_ref().filter(|p| !p.is_empty()) else {
                    return WireReply::err("Missing sendFiles.");
                };
                let mut sent_total = 0usize;
                let mut staged_total = 0usize;
                let mut failed = 0usize;
                for raw in paths {
                    let path = std::path::Path::new(raw);
                    if !path.is_file() {
                        return WireReply::err(format!("File not found: {}", path.display()));
                    }
                    let (sent, errors) =
                        send_file_to_paired_peers(&self.file_transfer, &self.config.root_dir, path);
                    failed += errors.len();
                    if sent > 0 {
                        sent_total += 1;
                    } else {
                        match self.file_transfer.stage_file(path) {
                            Ok(_) => staged_total += 1,
                            Err(err) => return WireReply::err(err.to_string()),
                        }
                    }
                }
                WireReply::ok_with_message(
                    self.snapshot_state(false, false, None, false),
                    delivery_message(format!("Sent {sent_total} file(s), staged {staged_total} file(s)."), failed),
                )
            }
            "sendSharedText" => {
                let Some(id_str) = req.shared_text_id.as_deref() else {
                    return WireReply::err("Missing sharedTextId.");
                };
                let Ok(id) = Uuid::parse_str(id_str) else {
                    return WireReply::err("Invalid sharedTextId.");
                };
                let text = match crate::shared_text::read_shared_text(id) {
                    Ok(t) => t,
                    Err(err) => return WireReply::err(err.to_string()),
                };
                let file_name = format!("piulink-shared-text-{}.txt", id.simple());
                let (sent, errors) = send_text_to_paired_peers(
                    &self.file_transfer,
                    &self.config.root_dir,
                    &file_name,
                    &text,
                );
                if sent > 0 {
                    crate::shared_text::delete_shared_text(id);
                    WireReply::ok_with_message(
                        self.snapshot_state(false, false, None, false),
                        delivery_message(format!("Sent shared text ({} bytes) to {sent} peer(s).", text.len()), errors.len()),
                    )
                } else {
                    WireReply::ok_with_message(
                        self.snapshot_state(false, false, None, false),
                        delivery_message(format!(
                            "Loaded shared text ({} bytes); retained until a paired peer is available.",
                            text.len()
                        ), errors.len()),
                    )
                }
            }
            "diagnostics" => {
                self.cached_has_physical_display = crate::companion::has_active_physical_display();
                let snapshot = HostDiagnosticsService::new(self.config.clone()).check();
                let mut reply = WireReply::ok(self.snapshot_state(false, false, None, false));
                reply.diagnostics = Some(snapshot);
                reply
            }
            "hostAction" => {
                let action = req.action_name.as_deref().unwrap_or_default();
                let is_privileged = matches!(
                    action,
                    "enableSsh"
                        | "disableSsh"
                        | "disableVdd"
                        | "wingetVdd"
                        | "openHostConsole"
                        | "createVdd"
                        | "installMic"
                        | "installSpeaker"
                        | "endStream"
                        | "disconnectStream"
                        | "repairDesktop"
                        | "recoverWindows"
                        | "shutdown"
                        | "exit"
                );
                if is_privileged {
                    if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                        return WireReply::err(err);
                    }
                }
                match action {
                    "refreshStatus" => {
                        self.refresh_probes();
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            "Host status refreshed.",
                        )
                    }
                    "start" => {
                        if self.allow_shell_launch {
                            let port = self.config.get_configured_http_port();
                            if let Err(err) = crate::service_control::start_service_with_fallback(
                                crate::service_control::RUST_STREAM_SERVICE_NAME,
                                Some(port),
                            ) {
                                return WireReply::err(format!(
                                    "Failed to start streaming service: {err}"
                                ));
                            }
                            self.refresh_active_stream_count();
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            "Streaming service started.",
                        )
                    }
                    "stop" => {
                        if self.allow_shell_launch {
                            if let Err(err) = crate::service_control::stop_service_with_fallback(
                                crate::service_control::RUST_STREAM_SERVICE_NAME,
                            ) {
                                return WireReply::err(format!(
                                    "Failed to stop streaming service: {err}"
                                ));
                            }
                            self.active_stream_count = 0;
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            "Streaming service stopped.",
                        )
                    }
                    "restart" | "restartEngine" => {
                        if self.allow_shell_launch {
                            let port = self.config.get_configured_http_port();
                            if let Err(err) = crate::service_control::restart_service_with_fallback(
                                crate::service_control::RUST_STREAM_SERVICE_NAME,
                                Some(port),
                            ) {
                                return WireReply::err(format!(
                                    "Failed to restart streaming service: {err}"
                                ));
                            }
                            self.refresh_active_stream_count();
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            "Streaming service restarted.",
                        )
                    }
                    "startHostDaemon" => WireReply::ok_with_message(
                        self.snapshot_state(false, false, None, false),
                        "Host daemon is already running.",
                    ),
                    "repairDesktop" => match self.recovery.repair_desktop() {
                        Ok(report) if report.succeeded => {
                            self.cached_has_physical_display =
                                crate::companion::has_active_physical_display();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                report.message,
                            )
                        }
                        Ok(report) => WireReply::err(report.message),
                        Err(err) => WireReply::err(err.to_string()),
                    },
                    "recoverWindows" => {
                        let report = match self.recovery.repair_desktop() {
                            Ok(report) => report,
                            Err(err) => return WireReply::err(err.to_string()),
                        };
                        if !report.succeeded {
                            return WireReply::err(report.message);
                        }
                        self.cached_has_physical_display =
                            crate::companion::has_active_physical_display();
                        let msg = if self.allow_shell_launch && !report.had_pending_journal {
                            let moved = crate::display_topology::gather_windows_to_primary();
                            format!("Recovered {moved} window(s) onto the primary display.")
                        } else {
                            report.message
                        };
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            msg,
                        )
                    }
                    "endStream" | "disconnectStream" => {
                        let msg = if self.allow_shell_launch {
                            let admin_port = self.config.derived_ports().admin;
                            match crate::stream_admin::close_active_app(Some(admin_port), None) {
                                Ok(_) => {
                                    self.active_stream_count = 0;
                                    "Streaming session disconnected.".to_string()
                                }
                                Err(err) => {
                                    self.active_stream_count =
                                        crate::stream_admin::get_stream_state_on_port(
                                            admin_port, None,
                                        )
                                        .map(|s| s.active_streams)
                                        .unwrap_or(0);
                                    if self.active_stream_count == 0 {
                                        "No active streaming session to disconnect.".to_string()
                                    } else {
                                        return WireReply::err(format!(
                                            "Failed to disconnect streaming session: {err}"
                                        ));
                                    }
                                }
                            }
                        } else {
                            self.active_stream_count = 0;
                            "Streaming session disconnected.".to_string()
                        };
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            msg,
                        )
                    }
                    "createVdd" => {
                        if self.allow_shell_launch {
                            let req_id = Uuid::new_v4().to_string();
                            let owner = self.lock_authority().host_fingerprint().to_string();
                            let enabled_via_service =
                                crate::stream_admin::virtual_display_enable(None, &req_id, &owner)
                                    .is_ok_and(|s| s.enabled);
                            if !enabled_via_service {
                                if let Err(err) =
                                    crate::virtual_devices::set_vdd_enabled_elevated(true)
                                {
                                    self.cached_vdev = self.virtual_devices.probe();
                                    return WireReply::err(format!(
                                        "Failed to enable virtual display: {err}"
                                    ));
                                }
                            }
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!(
                                    "Virtual display enabled (live status: {}).",
                                    self.cached_vdev.vdd_status
                                ),
                            )
                        } else {
                            self.cached_vdev = self.virtual_devices.probe();
                            let msg = if self.cached_vdev.vdd_installed {
                                format!(
                                    "Virtual display driver detected; toggling active state requires elevated driver control (live status: {}).",
                                    self.cached_vdev.vdd_status
                                )
                            } else {
                                format!(
                                    "Virtual display driver is not installed; install MttVDD first (live status: {}).",
                                    self.cached_vdev.vdd_status
                                )
                            };
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                msg,
                            )
                        }
                    }
                    "disableVdd" => {
                        if self.allow_shell_launch {
                            let disabled_via_service =
                                crate::stream_admin::virtual_display_disable(None)
                                    .is_ok_and(|s| !s.enabled);
                            if !disabled_via_service {
                                if let Err(err) =
                                    crate::virtual_devices::set_vdd_enabled_elevated(false)
                                {
                                    self.cached_vdev = self.virtual_devices.probe();
                                    return WireReply::err(format!(
                                        "Failed to disable virtual display: {err}"
                                    ));
                                }
                            }
                            self.preferences.exclusive_display = false;
                            if let Err(err) = self.config.save_preferences(&self.preferences) {
                                self.cached_vdev = self.virtual_devices.probe();
                                return WireReply::err(format!(
                                    "Virtual display disabled, but failed to save preference: {err}"
                                ));
                            }
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!(
                                    "Virtual display disabled (live status: {}).",
                                    self.cached_vdev.vdd_status
                                ),
                            )
                        } else {
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::err(format!(
                                "Disabling virtual display requires elevated driver control (live status: {}).",
                                self.cached_vdev.vdd_status
                            ))
                        }
                    }
                    "wingetVdd" => {
                        if self.allow_shell_launch {
                            let has_display_package = self.virtual_devices.has_display_package();
                            let mut direct_err: Option<String> = None;
                            if has_display_package {
                                if let Err(err) = self
                                    .virtual_devices
                                    .dispatch_flag_with_os("--msi-install-display", true)
                                {
                                    direct_err = Some(err.to_string());
                                }
                                self.cached_vdev = self.virtual_devices.probe();
                            }
                            if !self.cached_vdev.vdd_installed {
                                if has_display_package {
                                    let elevated = match std::env::current_exe() {
                                        Ok(exe) => crate::virtual_devices::run_elevated_executable(
                                            &exe,
                                            "--msi-install-display",
                                            exe.parent(),
                                            true,
                                        ),
                                        Err(err) => Err(anyhow::anyhow!(
                                            "resolve current executable failed: {err}"
                                        )),
                                    };
                                    self.cached_vdev = self.virtual_devices.probe();
                                    match elevated {
                                        Ok(0) => {}
                                        Ok(code) => {
                                            let detail = direct_err
                                                .map(|first| {
                                                    format!(" (direct attempt: {first})")
                                                })
                                                .unwrap_or_default();
                                            return WireReply::err(format!(
                                                "Virtual display driver installation failed with elevation exit {code}{detail}."
                                            ));
                                        }
                                        Err(err) => {
                                            let detail = direct_err
                                                .map(|first| {
                                                    format!(" (direct attempt: {first})")
                                                })
                                                .unwrap_or_default();
                                            return WireReply::err(format!(
                                                "Virtual display driver installation failed: {err}{detail}"
                                            ));
                                        }
                                    }
                                    if !self.cached_vdev.vdd_installed {
                                        let detail = direct_err
                                            .map(|first| {
                                                format!(" (direct attempt: {first})")
                                            })
                                            .unwrap_or_default();
                                        return WireReply::err(format!(
                                            "Virtual display driver installation did not register a compatible device (live status: {}){detail}.",
                                            self.cached_vdev.vdd_status
                                        ));
                                    }
                                } else if let Err(err) =
                                    crate::virtual_devices::install_vdd_from_winget()
                                {
                                    self.cached_vdev = self.virtual_devices.probe();
                                    return WireReply::err(format!("{err}"));
                                }
                            }
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!(
                                    "虚拟显示器驱动已就绪（当前状态：{}）。",
                                    self.cached_vdev.vdd_status
                                ),
                            )
                        } else {
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::err(format!(
                                "Installing Virtual Display Driver requires elevated shell launch (live status: {}).",
                                self.cached_vdev.vdd_status
                            ))
                        }
                    }
                    "openVddReleases" => {
                        if self.allow_shell_launch {
                            if let Err(err) = launch_shell_target(VIRTUAL_DISPLAY_DRIVER_RELEASES) {
                                return WireReply::err(format!(
                                    "Failed to open VDD releases URL: {err}"
                                ));
                            }
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            VIRTUAL_DISPLAY_DRIVER_RELEASES,
                        )
                    }
                    "openMicDriverPage" | "openSpeakerDriverPage" => {
                        if self.allow_shell_launch {
                            if let Err(err) = launch_shell_target(VB_CABLE_DOWNLOAD) {
                                return WireReply::err(format!(
                                    "Failed to open virtual audio driver download URL: {err}"
                                ));
                            }
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            VB_CABLE_DOWNLOAD,
                        )
                    }
                    "openVigemReleases" => {
                        if self.allow_shell_launch {
                            if let Err(err) = launch_shell_target(VIGEMBUS_RELEASES) {
                                return WireReply::err(format!(
                                    "Failed to open ViGEmBus releases URL: {err}"
                                ));
                            }
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            VIGEMBUS_RELEASES,
                        )
                    }
                    "installSpeaker" => {
                        if self.allow_shell_launch {
                            let mut guided_msg = None;
                            if self.virtual_devices.has_speaker_package() {
                                let direct = self
                                    .virtual_devices
                                    .dispatch_flag_with_os("--msi-install-speaker", true);
                                if let Err(first_err) = direct {
                                    let elevated = std::env::current_exe().ok().and_then(|exe| {
                                        crate::virtual_devices::run_elevated_executable(
                                            &exe,
                                            "--msi-install-speaker",
                                            exe.parent(),
                                            true,
                                        )
                                        .ok()
                                    });
                                    if elevated != Some(0) {
                                        self.cached_vdev = self.virtual_devices.probe();
                                        return WireReply::err(format!(
                                            "Virtual speaker installation failed: {first_err}"
                                        ));
                                    }
                                }
                            } else {
                                match crate::virtual_devices::install_virtual_microphone_guided() {
                                    Ok(msg) => guided_msg = Some(msg),
                                    Err(err) => {
                                        self.cached_vdev = self.virtual_devices.probe();
                                        return WireReply::err(format!("{err}"));
                                    }
                                }
                            }
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                guided_msg.unwrap_or_else(|| {
                                    format!(
                                        "虚拟扬声器安装完成（当前状态：{}）。",
                                        self.cached_vdev.speaker_status
                                    )
                                }),
                            )
                        } else {
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::err(format!(
                                "Virtual speaker setup requires elevated driver installation (live status: {}).",
                                self.cached_vdev.speaker_status
                            ))
                        }
                    }
                    "installMic" => {
                        if self.allow_shell_launch {
                            let mut guided_msg = None;
                            if self.virtual_devices.has_mic_package() {
                                let direct = self
                                    .virtual_devices
                                    .dispatch_flag_with_os("--msi-install-microphone", true);
                                if let Err(first_err) = direct {
                                    let elevated = std::env::current_exe().ok().and_then(|exe| {
                                        crate::virtual_devices::run_elevated_executable(
                                            &exe,
                                            "--msi-install-microphone",
                                            exe.parent(),
                                            true,
                                        )
                                        .ok()
                                    });
                                    if elevated != Some(0) {
                                        self.cached_vdev = self.virtual_devices.probe();
                                        return WireReply::err(format!(
                                            "Virtual microphone installation failed: {first_err}"
                                        ));
                                    }
                                }
                            } else {
                                match crate::virtual_devices::install_virtual_microphone_guided() {
                                    Ok(msg) => guided_msg = Some(msg),
                                    Err(err) => {
                                        self.cached_vdev = self.virtual_devices.probe();
                                        return WireReply::err(format!("{err}"));
                                    }
                                }
                            }
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                guided_msg.unwrap_or_else(|| {
                                    format!(
                                        "虚拟麦克风安装完成（当前状态：{}）。",
                                        self.cached_vdev.mic_status
                                    )
                                }),
                            )
                        } else {
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::err(format!(
                                "Virtual microphone setup requires elevated driver installation (live status: {}).",
                                self.cached_vdev.mic_status
                            ))
                        }
                    }
                    "openSoundSettings" => {
                        if self.allow_shell_launch {
                            if let Err(err) = launch_shell_target("ms-settings:sound") {
                                return WireReply::err(format!(
                                    "Failed to open Windows Sound settings: {err}"
                                ));
                            }
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                "ms-settings:sound",
                            )
                        } else {
                            WireReply::err(
                                "Opening Windows Sound settings requires an interactive shell session.",
                            )
                        }
                    }
                    "enableSsh" => {
                        if self.allow_shell_launch {
                            if let Err(err) = crate::ssh::set_openssh_enabled(true) {
                                self.cached_ssh = self.ssh.probe_status();
                                return WireReply::err(format!(
                                    "Failed to enable OpenSSH Server: {err}"
                                ));
                            }
                            self.cached_ssh = self.ssh.probe_status();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!("OpenSSH Server enabled (live status: {}).", self.cached_ssh.status),
                            )
                        } else {
                            self.cached_ssh = self.ssh.probe_status();
                            WireReply::err(format!(
                                "OpenSSH service control requires elevated SCM privileges (live status: {}).",
                                self.cached_ssh.status
                            ))
                        }
                    }
                    "disableSsh" => {
                        if self.allow_shell_launch {
                            if let Err(err) = crate::ssh::set_openssh_enabled(false) {
                                self.cached_ssh = self.ssh.probe_status();
                                return WireReply::err(format!(
                                    "Failed to disable OpenSSH Server: {err}"
                                ));
                            }
                            self.cached_ssh = self.ssh.probe_status();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!("OpenSSH Server disabled (live status: {}).", self.cached_ssh.status),
                            )
                        } else {
                            self.cached_ssh = self.ssh.probe_status();
                            WireReply::err(format!(
                                "OpenSSH service control requires elevated SCM privileges (live status: {}).",
                                self.cached_ssh.status
                            ))
                        }
                    }
                    "openWebAccess" => {
                        let rv_servers = self.lock_authority().rendezvous_servers();
                        if !self.allow_shell_launch {
                            let service =
                                super::runtime::select_web_access_service_url(&rv_servers);
                            return WireReply::err(format!(
                                "Opening Web Access requires an interactive shell session (service: {service})."
                            ));
                        }
                        let ready_url = match start_or_reuse_web_access_session(
                            &self.web_access_session,
                            &rv_servers,
                        ) {
                            Ok(url) => url,
                            Err(err) => return WireReply::err(err),
                        };
                        let _ = crate::clipboard::set_clipboard_text(&ready_url);
                        if let Err(err) = launch_shell_target(&ready_url) {
                            return WireReply::err(format!(
                                "Failed to open Web Access URL: {err}"
                            ));
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            format!("网页免安装访问链接已复制到剪贴板并在浏览器打开：{ready_url}"),
                        )
                    }
                    "openSendFiles" => {
                        if self.allow_shell_launch {
                            let ft = self.file_transfer.clone();
                            let root_dir = self.config.root_dir.clone();
                            let _ = std::thread::Builder::new()
                                .name("piulink-send-files-dialog".to_string())
                                .spawn(move || {
                                    if let Ok(paths) = pick_files_to_send_dialog() {
                                        for path in paths {
                                            let (sent, _errs) =
                                                send_file_to_paired_peers(&ft, &root_dir, &path);
                                            if sent == 0 {
                                                let _ = ft.stage_file(&path);
                                            }
                                        }
                                    }
                                });
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            "Send files dialog opened.",
                        )
                    }
                    "openInbox" => {
                        let inbox = PathBuf::from(&self.preferences.file_inbox);
                        let _ = std::fs::create_dir_all(&inbox);
                        let inbox_str = inbox.to_string_lossy().to_string();
                        if self.allow_shell_launch {
                            if let Err(err) = launch_shell_target(&inbox_str) {
                                return WireReply::err(format!(
                                    "Failed to open inbox folder: {err}"
                                ));
                            }
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            inbox_str,
                        )
                    }
                    "openHostLogs" => {
                        let logs_dir = self.config.root_dir.join("logs");
                        let _ = std::fs::create_dir_all(&logs_dir);
                        let logs_str = logs_dir.to_string_lossy().to_string();
                        if self.allow_shell_launch {
                            if let Err(err) = launch_shell_target(&logs_str) {
                                return WireReply::err(format!(
                                    "Failed to open host logs folder: {err}"
                                ));
                            }
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            logs_str,
                        )
                    }
                    "openHostConsole" => {
                        self.open_console_requested.store(true, Ordering::SeqCst);
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            "Host status console signaled.",
                        )
                    }
                    "shutdown" | "exit" => {
                        self.shutdown_requested.store(true, Ordering::SeqCst);
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            "Host shutdown requested.",
                        )
                    }
                    other => WireReply::err(format!("Unsupported hostAction: {other}")),
                }
            }
            "exit" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                self.shutdown_requested.store(true, Ordering::SeqCst);
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            other => WireReply::err(format!("Unknown command: {other}")),
        }
    }
}
