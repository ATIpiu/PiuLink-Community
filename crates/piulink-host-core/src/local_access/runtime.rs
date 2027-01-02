use super::shell::supported_languages;
use super::wire::{Languages, WireState};
use crate::access_authority::{normalize_rendezvous_server, DeviceAccessAuthority, DeviceOutcome};
use crate::config::{HostConfig, HostPreferences};
use crate::diagnostics::{detect_lan_ipv4, probe_tailscale};
use crate::file_transfer::FileTransferManager;
use crate::invite_bridge::PreloginInviteBridge;
use crate::models::ComponentState;
use crate::recovery::DisplayRecoveryJournal;
use crate::ssh::{SshManager, SshServerStatus};
use crate::virtual_devices::{VirtualDeviceManager, VirtualDeviceStatus};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Managed handle to an interactive `piulink-web-host.exe` child session.
/// Dropping/taking `stdin` signals clean WebRTC teardown inside `piulink-web-host.exe`.
pub struct WebAccessSessionHandle {
    pub service_url: String,
    pub ready_url: String,
    pub stdin: Arc<Mutex<Option<ChildStdin>>>,
    pub alive: Arc<AtomicBool>,
}

impl WebAccessSessionHandle {
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire) && !self.ready_url.is_empty()
    }

    pub fn close(&self) {
        self.alive.store(false, Ordering::Release);
        let _ = self.stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

impl Drop for WebAccessSessionHandle {
    fn drop(&mut self) {
        self.close();
    }
}

/// Selects an `https://<host>/piulink/` rendezvous base URL suitable for browser WebRTC access,
/// preferring domain-named endpoints over raw IP literals so browser TLS validation succeeds.
pub fn select_web_access_service_url(servers: &[String]) -> String {
    let normalized: Vec<String> = servers
        .iter()
        .filter_map(|s| normalize_rendezvous_server(s))
        .collect();
    for url in &normalized {
        if let Some(after_scheme) = url.strip_prefix("https://") {
            let authority = after_scheme.split('/').next().unwrap_or("");
            let host = if let Some(after_bracket) = authority.strip_prefix('[') {
                after_bracket.split(']').next().unwrap_or("")
            } else {
                authority.split(':').next().unwrap_or(authority)
            };
            if !host.is_empty() && host.parse::<std::net::IpAddr>().is_err() {
                return url.clone();
            }
        }
    }
    normalized
        .into_iter()
        .next()
        .unwrap_or_else(|| "https://atipiu.org:8443/piulink/".to_string())
}

pub fn resolve_web_host_executable() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("piulink-web-host.exe")))
        .filter(|p| p.is_file())
        .or_else(|| {
            std::env::var_os("ProgramFiles").map(|pf| {
                PathBuf::from(pf)
                    .join("ATIPiu Labs")
                    .join("PiuLink Host")
                    .join("piulink-web-host.exe")
            })
        })
        .filter(|p| p.is_file())
}

#[cfg(windows)]
fn prompt_web_access_approval_dialog(offer_id: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO,
    };
    let code6: String = offer_id.chars().take(6).collect::<String>().to_ascii_uppercase();
    let text = format!(
        "检测到来自浏览器的「网页免安装访问」连接请求。\n\n\
         浏览器确认码：{code6}\n\n\
         请核对网页端显示的 6 位确认码完全一致后，点击「是」允许投屏与控制（点击「否」拒绝）。"
    );
    let title_w = super::shell::wide("PiuLink 网页免安装访问确认");
    let text_w = super::shell::wide(&text);
    let rc = unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text_w.as_ptr(),
            title_w.as_ptr(),
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_TOPMOST | MB_SETFOREGROUND,
        )
    };
    rc == IDYES
}

#[cfg(not(windows))]
fn prompt_web_access_approval_dialog(_offer_id: &str) -> bool {
    false
}

pub fn start_or_reuse_web_access_session(
    slot: &Arc<Mutex<Option<WebAccessSessionHandle>>>,
    servers: &[String],
) -> std::result::Result<String, String> {
    let service_url = select_web_access_service_url(servers);
    {
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.as_ref() {
            if existing.is_alive() && existing.service_url == service_url {
                return Ok(existing.ready_url.clone());
            }
        }
        if let Some(stale) = guard.take() {
            stale.close();
        }
    }

    let Some(exe_path) = resolve_web_host_executable() else {
        return Err(
            "未找到网页免安装访问组件 piulink-web-host.exe，请确认 PiuLink Host 安装完整。"
                .to_string(),
        );
    };

    let mut cmd = Command::new(&exe_path);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|err| format!("启动 piulink-web-host.exe 失败: {err}"))?;

    let Some(mut child_stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("无法打开 piulink-web-host.exe 标准输入管道。".to_string());
    };
    let Some(child_stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("无法打开 piulink-web-host.exe 标准输出管道。".to_string());
    };

    let start_payload = serde_json::json!({
        "service": service_url,
        "presentation": false,
    });
    if let Err(err) = writeln!(child_stdin, "{start_payload}").and_then(|_| child_stdin.flush()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("向 piulink-web-host.exe 发送启动配置失败: {err}"));
    }

    let shared_stdin = Arc::new(Mutex::new(Some(child_stdin)));
    let alive = Arc::new(AtomicBool::new(true));
    let (startup_tx, startup_rx) = std::sync::mpsc::channel::<std::result::Result<String, String>>();

    let reader_stdin = shared_stdin.clone();
    let reader_alive = alive.clone();
    let _ = std::thread::Builder::new()
        .name("piulink-web-host-supervisor".to_string())
        .spawn(move || {
            let mut reader = BufReader::new(child_stdout);
            let mut line = String::new();
            let mut startup_tx = Some(startup_tx);
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let Ok(msg) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
                            continue;
                        };
                        let kind = msg.get("type").and_then(|v| v.as_str()).unwrap_or("");
                        let value = msg.get("value").and_then(|v| v.as_str()).unwrap_or("");
                        match kind {
                            "ready" if !value.trim().is_empty() => {
                                if let Some(tx) = startup_tx.take() {
                                    let _ = tx.send(Ok(value.trim().to_string()));
                                }
                            }
                            "error" => {
                                let detail = if value.trim().is_empty() {
                                    "网页免安装访问会话初始化失败".to_string()
                                } else {
                                    value.trim().to_string()
                                };
                                if let Some(tx) = startup_tx.take() {
                                    let _ = tx.send(Err(detail));
                                }
                                break;
                            }
                            "approval" if !value.trim().is_empty() => {
                                let offer_id = value.trim().to_string();
                                let allow = prompt_web_access_approval_dialog(&offer_id);
                                let decision = serde_json::json!({
                                    "type": "decision",
                                    "id": offer_id,
                                    "allow": allow,
                                });
                                let mut guard =
                                    reader_stdin.lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(stdin) = guard.as_mut() {
                                    let _ = writeln!(stdin, "{decision}")
                                        .and_then(|_| stdin.flush());
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            if let Some(tx) = startup_tx.take() {
                let _ = tx.send(Err(
                    "piulink-web-host.exe 在生成网页访问链接前已退出。".to_string(),
                ));
            }
            reader_alive.store(false, Ordering::Release);
            let _ = reader_stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
            let _ = child.wait();
        });

    match startup_rx.recv_timeout(Duration::from_secs(8)) {
        Ok(Ok(ready_url)) => {
            let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(prev) = guard.replace(WebAccessSessionHandle {
                service_url,
                ready_url: ready_url.clone(),
                stdin: shared_stdin,
                alive,
            }) {
                prev.close();
            }
            Ok(ready_url)
        }
        Ok(Err(err)) => {
            alive.store(false, Ordering::Release);
            let _ = shared_stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
            Err(err)
        }
        Err(_) => {
            alive.store(false, Ordering::Release);
            let _ = shared_stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
            Err("等待网页免安装访问服务生成链接超时（请检查网络连接或信令服务器配置）。".to_string())
        }
    }
}

pub struct HostRuntimeState {
    pub config: HostConfig,
    pub preferences: HostPreferences,
    pub authority: Arc<Mutex<DeviceAccessAuthority>>,
    pub recovery: DisplayRecoveryJournal,
    pub virtual_devices: VirtualDeviceManager,
    pub ssh: SshManager,
    pub file_transfer: FileTransferManager,
    pub invite_bridge: Option<PreloginInviteBridge>,
    pub cached_vdev: VirtualDeviceStatus,
    pub cached_has_physical_display: bool,
    pub cached_ssh: SshServerStatus,
    pub cached_tailscale_ready: bool,
    pub cached_tailscale_ip: Option<String>,
    pub allow_shell_launch: bool,
    pub allow_registry_autostart: bool,
    pub companion_listening: bool,
    pub file_transfer_listening: bool,
    pub active_stream_count: u32,
    pub active_stream_fingerprints: Vec<String>,
    pub headless: bool,
    pub shutdown_requested: Arc<AtomicBool>,
    pub open_console_requested: Arc<AtomicBool>,
    pub web_access_session: Arc<Mutex<Option<WebAccessSessionHandle>>>,
    /// Callback invoked immediately when a peer's trust is revoked or removed (`Some(fp)`),
    /// or when the host password is changed/cleared (`None`, meaning all peers).
    pub on_session_revoked: Option<Arc<dyn Fn(Option<&str>) + Send + Sync>>,
}

impl HostRuntimeState {
    pub fn new(
        config: HostConfig,
        authority: DeviceAccessAuthority,
        recovery: DisplayRecoveryJournal,
        shutdown_requested: Arc<AtomicBool>,
    ) -> Self {
        Self::new_shared(
            config,
            Arc::new(Mutex::new(authority)),
            recovery,
            shutdown_requested,
        )
    }

    pub fn new_shared(
        config: HostConfig,
        authority: Arc<Mutex<DeviceAccessAuthority>>,
        recovery: DisplayRecoveryJournal,
        shutdown_requested: Arc<AtomicBool>,
    ) -> Self {
        let root = config.root_dir.clone();
        let preferences = config.load_preferences();
        let virtual_devices = VirtualDeviceManager::new(
            root.join("virtual-devices-state.json"),
            vec![root.join("drivers")],
        );
        let ssh = SshManager::new(
            root.join("ssh").join("authorized_keys"),
            root.join("ssh").join("sshd_config"),
        );
        let file_transfer = FileTransferManager::new(
            root.join("file-transfer.json"),
            root.join("staging"),
        );
        let cached_vdev = VirtualDeviceStatus::default();
        let cached_ssh = SshServerStatus {
            installed: false,
            running: false,
            status: "Not probed".to_string(),
            username: std::env::var("USERNAME").unwrap_or_default(),
            port: crate::ssh::DEFAULT_SSH_PORT,
            authorized_keys_path: root
                .join("ssh")
                .join("authorized_keys")
                .display()
                .to_string(),
        };
        let cached_tailscale_ready = false;
        let cached_tailscale_ip = None;
        Self {
            config,
            preferences,
            authority,
            recovery,
            virtual_devices,
            ssh,
            file_transfer,
            invite_bridge: None,
            cached_vdev,
            cached_has_physical_display: crate::companion::has_active_physical_display(),
            cached_ssh,
            cached_tailscale_ready,
            cached_tailscale_ip,
            allow_shell_launch: false,
            allow_registry_autostart: false,
            companion_listening: false,
            file_transfer_listening: false,
            active_stream_count: 0,
            active_stream_fingerprints: Vec::new(),
            headless: true,
            shutdown_requested,
            open_console_requested: Arc::new(AtomicBool::new(false)),
            web_access_session: Arc::new(Mutex::new(None)),
            on_session_revoked: None,
        }
    }

    pub fn probe_tailscale_status() -> (bool, Option<String>) {
        let (ts_health, ts_ip) = probe_tailscale();
        (ts_health.state == ComponentState::Ready, ts_ip)
    }

    pub fn refresh_probes(&mut self) {
        self.cached_vdev = self.virtual_devices.probe();
        self.cached_has_physical_display = crate::companion::has_active_physical_display();
        self.cached_ssh = self.ssh.probe_status();
        let (ts_health, ts_ip) = probe_tailscale();
        self.cached_tailscale_ready = ts_health.state == ComponentState::Ready;
        self.cached_tailscale_ip = ts_ip;
        self.refresh_active_stream_count();
    }

    pub(super) fn refresh_active_stream_count(&mut self) {
        if !self.allow_shell_launch {
            return;
        }
        let admin_port = self.config.derived_ports().admin;
        let host_fp = self.lock_authority().host_fingerprint().to_string();
        match crate::stream_admin::get_stream_state_on_port(admin_port, Some(host_fp.as_str())) {
            Ok(st) => {
                self.active_stream_count = st.active_streams;
                self.active_stream_fingerprints = st.active_stream_fingerprints;
            }
            Err(_) => {
                self.active_stream_count = 0;
                self.active_stream_fingerprints.clear();
            }
        }
    }

    pub(super) fn lock_authority(&self) -> std::sync::MutexGuard<'_, DeviceAccessAuthority> {
        self.authority.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn sync_invite_bridge(&self) {
        if let Some(bridge) = &self.invite_bridge {
            let auth = self.lock_authority();
            let _ = bridge.publish(
                &auth.host_id().to_string(),
                auth.host_fingerprint(),
                auth.invite_link(),
            );
        }
    }

    /// Requires a host password to be configured AND explicitly supplied and verified.
    /// Used when granting permanent device trust (`trustDevice`, `registerDevice(trusted=true)`).
    pub(super) fn require_verified_password(
        &self,
        provided: Option<&str>,
    ) -> std::result::Result<(), String> {
        let auth = self.lock_authority();
        if !auth.has_password() {
            return Err("Host password is required for this operation.".to_string());
        }
        let Some(pwd) = provided.filter(|p| !p.is_empty()) else {
            return Err("Host password is required for this operation.".to_string());
        };
        auth.verify_password_checked(pwd)
    }

    /// Requires a host password to be configured before exposing the host via
    /// public/P2P invite or granting trust to a device. If a password is supplied
    /// in the request, it is also verified against the configured host password.
    pub(super) fn require_password_for_remote_exposure(
        &self,
        provided: Option<&str>,
    ) -> std::result::Result<(), String> {
        let auth = self.lock_authority();
        if !auth.has_password() {
            return Err("Host password is required for this operation.".to_string());
        }
        if let Some(pwd) = provided.filter(|p| !p.is_empty()) {
            auth.verify_password_checked(pwd)?;
        }
        Ok(())
    }

    /// For local same-user settings and actions: never blocks when no host password
    /// is configured or when invoked locally without a password, but still rejects
    /// an explicitly supplied wrong password.
    pub(super) fn verify_optional_local_password(
        &self,
        provided: Option<&str>,
    ) -> std::result::Result<(), String> {
        let auth = self.lock_authority();
        if auth.has_password() {
            if let Some(pwd) = provided.filter(|p| !p.is_empty()) {
                auth.verify_password_checked(pwd)?;
            }
        }
        Ok(())
    }

    pub fn snapshot_state(
        &self,
        include_languages: bool,
        include_devices: bool,
        device_outcome: Option<DeviceOutcome>,
        reveal_password: bool,
    ) -> WireState {
        let (
            enabled,
            link,
            devices,
            current_password,
            approval,
            invitation_presentations,
            has_password,
            host_fingerprint,
            authorized_device_count,
            rendezvous_servers,
            remote_code,
            temp_password,
            temp_password_rotation_mode,
            temp_password_rotation_minutes,
            temp_password_updated_at_epoch_secs,
        ) = {
            let mut auth = self.lock_authority();
            let _ = auth.maybe_rotate_expired_temp_password();
            let enabled = auth.invite_enabled();
            let link = if enabled {
                auth.invite_link().map(ToOwned::to_owned)
            } else {
                None
            };
            let devices = if include_devices {
                Some(auth.devices().to_vec())
            } else {
                None
            };
            let current_password = if reveal_password {
                auth.reveal_password().map(|z| (*z).clone())
            } else {
                None
            };
            (
                enabled,
                link,
                devices,
                current_password,
                auth.pending_approval(),
                auth.invitation_presentations(),
                auth.has_password(),
                Some(auth.host_fingerprint().to_string()),
                Some(auth.devices().len() as u32),
                auth.rendezvous_servers(),
                auth.remote_code(),
                auth.temp_password(),
                auth.temp_password_rotation_mode().as_str().to_string(),
                auth.temp_password_rotation_minutes(),
                auth.temp_password_updated_at_epoch_secs(),
            )
        };
        let languages = if include_languages {
            Some(Languages {
                selected: self.preferences.language.clone(),
                options: supported_languages(),
            })
        } else {
            None
        };

        let vdd_enabled = self.cached_vdev.vdd_enabled;
        let vdd_status = self.cached_vdev.vdd_status.clone();
        let mic_ready = self.cached_vdev.mic_ready;
        let mic_status = self.cached_vdev.mic_status.clone();
        let ssh_running = self.cached_ssh.running;
        let ssh_status = self.cached_ssh.status.clone();

        let display_ready = crate::companion::is_host_display_ready(
            self.cached_has_physical_display,
            self.cached_vdev.vdd_installed,
        );

        let host_port = self.config.get_configured_http_port();
        let (stream_service_running, stream_service_state, stream_port_listening, stream_engine_issue) =
            if self.allow_shell_launch {
                let snap = crate::service_control::guardian_check();
                let expected_host_id = self.config.read_host_unique_id();
                let probe = crate::service_control::probe_local_stream_engine(
                    host_port,
                    expected_host_id.as_deref(),
                );
                let issue = probe.conflict_detail.or_else(|| {
                    if snap.installed
                        && snap.state == crate::service_control::ServiceRunState::Running
                        && !probe.verified
                        && !probe.worker_process_running
                    {
                        Some("串流引擎进程 piulink-stream-host.exe 未启动".to_string())
                    } else {
                        None
                    }
                });
                if snap.installed {
                    let running = snap.state == crate::service_control::ServiceRunState::Running;
                    let label = format!("{:?}", snap.state);
                    (running, Some(label), probe.verified, issue)
                } else {
                    (false, Some("NotInstalled".to_string()), probe.verified, issue)
                }
            } else {
                (true, None, true, None)
            };
        let service_stopped = !stream_service_running
            && stream_service_state.as_deref() == Some("Stopped");

        let effective_auto_start = if self.allow_registry_autostart {
            self.preferences.auto_start
                && (super::shell::query_windows_autostart(super::shell::CLIENT_AUTOSTART_VALUE_NAME)
                    .unwrap_or(false)
                    || super::shell::query_windows_autostart(super::shell::AUTOSTART_VALUE_NAME)
                        .unwrap_or(false))
        } else {
            self.preferences.auto_start
        };

        WireState {
            ready: display_ready && stream_service_running && stream_port_listening,
            enabled,
            link,
            approval,
            invitation_presentations,
            languages,
            devices,
            device_outcome,
            has_password,
            current_password,
            public_enabled: self.preferences.public_enabled,
            host_port,
            addresses: detect_lan_ipv4(),
            host_fingerprint,
            authorized_device_count,
            auto_start: effective_auto_start,
            silent_start: self.preferences.silent_start,
            recover_windows: self.preferences.recover_windows,
            exclusive_display: self.preferences.exclusive_display,
            smart_display: self.preferences.smart_display,
            static_low_hz: self.preferences.static_low_hz,
            session_guardian: self.preferences.session_guardian,
            auto_unlock_enabled: self.preferences.auto_unlock_enabled,
            vdd_installed: self.cached_vdev.vdd_installed,
            vdd_enabled,
            vdd_status,
            has_physical_display: self.cached_has_physical_display,
            display_ready,
            mic_ready,
            mic_has_package: self.cached_vdev.mic_has_package,
            mic_status,
            speaker_ready: self.cached_vdev.speaker_ready,
            speaker_has_package: self.cached_vdev.speaker_has_package,
            speaker_status: self.cached_vdev.speaker_status.clone(),
            vigembus_installed: self.cached_vdev.vigembus_installed,
            tailscale_ready: self.cached_tailscale_ready,
            tailscale_ip: self.cached_tailscale_ip.clone(),
            ssh_running,
            ssh_status,
            ssh_username: self.cached_ssh.username.clone(),
            ssh_port: self.cached_ssh.port,
            stream_service_running,
            stream_service_state,
            stream_port_listening,
            stream_engine_issue,
            service_stopped,
            active_stream_count: self.active_stream_count,
            active_stream_fingerprints: self.active_stream_fingerprints.clone(),
            companion_listening: self.companion_listening,
            file_transfer_listening: self.file_transfer_listening,
            file_inbox: self.preferences.file_inbox.clone(),
            rendezvous_servers,
            remote_code,
            temp_password,
            temp_password_rotation_mode,
            temp_password_rotation_minutes,
            temp_password_updated_at_epoch_secs,
        }
    }

}
