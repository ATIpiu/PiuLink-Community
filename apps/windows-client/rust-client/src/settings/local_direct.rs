use super::access::{AuthorizedDevice, Command, DeviceAction, DeviceOutcome, LanguageOption, Languages, State};
use piulink_host_core::access_authority::DeviceAccessAuthority;
use piulink_host_core::config::HostConfig;
use piulink_host_core::direct_invite::DirectInviteRunner;
use piulink_host_core::invite_bridge::PreloginInviteBridge;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::net::{SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command as ProcessCommand;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use zeroize::Zeroizing;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUN_VALUE: &str = piulink_host_core::local_access::CLIENT_AUTOSTART_VALUE_NAME;
const DEFAULT_HOST_PORT: u16 = 48989;

#[derive(Deserialize, Serialize)]
struct TrayPrefs {
    #[serde(default = "default_true")]
    silent_start: bool,
    #[serde(default = "default_language")]
    language: String,
}

impl Default for TrayPrefs {
    fn default() -> Self {
        Self {
            silent_start: true,
            language: default_language(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_language() -> String {
    "system".to_string()
}

#[derive(Deserialize, Serialize)]
struct PreloginInviteFile {
    #[serde(default)]
    enabled: bool,
    #[serde(rename = "hostId", default)]
    host_id: Option<String>,
    #[serde(rename = "hostFingerprint", default)]
    host_fingerprint: Option<String>,
    #[serde(rename = "inviteLink", default)]
    invite_link: Option<String>,
    #[serde(rename = "updatedAt", default)]
    updated_at: Option<String>,
}

pub(super) fn handle(command: &Command) -> Result<State, String> {
    match command {
        Command::Status | Command::Devices | Command::Language | Command::RevealPassword => {
            Ok(build_state())
        }
        Command::SetLanguage(code) => {
            let mut prefs = load_tray_prefs();
            prefs.language = code.clone();
            save_tray_prefs(&prefs)?;
            update_host_prefs(|hp| hp.language = code.clone())?;
            Ok(build_state())
        }
        Command::Enable => {
            ensure_invite_link(false)?;
            Ok(build_state())
        }
        Command::Rotate => {
            ensure_invite_link(true)?;
            Ok(build_state())
        }
        Command::RotateTempPassword => {
            let auth_arc = shared_authority()?;
            {
                let mut auth = auth_arc
                    .lock()
                    .map_err(|_| "本机邀请状态锁已损坏。".to_string())?;
                auth.reload_from_disk();
                auth.rotate_temp_password();
            }
            Ok(build_state())
        }
        Command::SetTempPassword(pw) => {
            let auth_arc = shared_authority()?;
            {
                let mut auth = auth_arc
                    .lock()
                    .map_err(|_| "本机邀请状态锁已损坏。".to_string())?;
                auth.reload_from_disk();
                auth.set_temp_password(pw).map_err(|e| e.to_string())?;
            }
            Ok(build_state())
        }
        Command::SetTempPasswordRotation { mode, minutes } => {
            let parsed = piulink_host_core::access_authority::TempPasswordRotationMode::parse(mode)
                .ok_or_else(|| "无效的临时密码切换策略。".to_string())?;
            let auth_arc = shared_authority()?;
            {
                let mut auth = auth_arc
                    .lock()
                    .map_err(|_| "本机邀请状态锁已损坏。".to_string())?;
                auth.reload_from_disk();
                auth.set_temp_password_rotation(parsed, *minutes)
                    .map_err(|e| e.to_string())?;
            }
            Ok(build_state())
        }
        Command::Disable => {
            disable_invite_link()?;
            Ok(build_state())
        }
        Command::Approve(_) | Command::RejectApproval(_) => Ok(build_state()),
        Command::SetHostPref { name, value } => {
            match name.as_str() {
                "autoStart" => {
                    let silent = effective_silent_start();
                    sync_client_autostart(*value, silent)?;
                    update_host_prefs(|hp| hp.auto_start = *value)?;
                    if let Err(err) = piulink_host_core::service_control::set_service_start_type_with_fallback(
                        piulink_host_core::service_control::RUST_STREAM_SERVICE_NAME,
                        *value,
                    ) {
                        eprintln!(
                            "[piulink-client] WARN: failed to update PiuLinkRustStream StartType(auto={value}): {err}"
                        );
                    }
                    if *value {
                        let snap = piulink_host_core::service_control::query_service_status(
                            piulink_host_core::service_control::RUST_STREAM_SERVICE_NAME,
                        );
                        if snap.installed
                            && snap.state == piulink_host_core::service_control::ServiceRunState::Stopped
                        {
                            let port = HostConfig::default().get_configured_http_port();
                            let _ = piulink_host_core::service_control::start_service_with_fallback(
                                piulink_host_core::service_control::RUST_STREAM_SERVICE_NAME,
                                Some(port),
                            );
                        }
                    }
                }
                "silentStart" => {
                    update_host_prefs(|hp| hp.silent_start = *value)?;
                    sync_client_silent_pref(*value)?;
                }
                "recoverWindows" => update_host_prefs(|hp| hp.recover_windows = *value)?,
                "sessionGuardian" => update_host_prefs(|hp| hp.session_guardian = *value)?,
                "autoUnlockEnabled" => update_host_prefs(|hp| hp.auto_unlock_enabled = *value)?,
                "exclusiveDisplay" => update_host_prefs(|hp| hp.exclusive_display = *value)?,
                "smartDisplay" => update_host_prefs(|hp| {
                    hp.smart_display = *value;
                    hp.recover_windows = *value;
                })?,
                "staticLowHz" => update_host_prefs(|hp| hp.static_low_hz = *value)?,
                _ => {}
            }
            Ok(build_state())
        }
        Command::HostAction { action, .. } => {
            match action.as_str() {
                "refreshStatus" => {}
                "start" => {
                    let port = HostConfig::default().get_configured_http_port();
                    piulink_host_core::service_control::start_service_with_fallback(
                        "PiuLinkRustStream",
                        Some(port),
                    )
                    .map_err(|e| format!("启动串流服务失败：{e}"))?;
                }
                "stop" => {
                    piulink_host_core::service_control::stop_service_with_fallback(
                        "PiuLinkRustStream",
                    )
                    .map_err(|e| format!("停止串流服务失败：{e}"))?;
                }
                "restart" | "restartEngine" => {
                    let port = HostConfig::default().get_configured_http_port();
                    piulink_host_core::service_control::restart_service_with_fallback(
                        "PiuLinkRustStream",
                        Some(port),
                    )
                    .map_err(|e| format!("重启串流服务失败：{e}"))?;
                }
                "startHostDaemon" => {
                    let host_exe = std::env::current_exe()
                        .ok()
                        .and_then(|exe| {
                            exe.parent()?
                                .parent()
                                .map(|r| r.join("PiuLink Host").join("PiuLink.Host.exe"))
                        })
                        .filter(|p| p.is_file());
                    let Some(host_exe) = host_exe else {
                        return Err("未找到 PiuLink.Host.exe，请检查本机被控端安装。".to_string());
                    };
                    let mut cmd = ProcessCommand::new(&host_exe);
                    if let Some(parent) = host_exe.parent() {
                        cmd.current_dir(parent);
                    }
                    cmd.arg("--silent")
                        .spawn()
                        .map_err(|e| format!("启动 PiuLink.Host 守护进程失败：{e}"))?;
                    std::thread::sleep(Duration::from_millis(450));
                }
                "wingetVdd" => {
                    piulink_host_core::virtual_devices::install_vdd_from_winget()
                        .map_err(|e| format!("{e}"))?;
                }
                "installMic" | "installSpeaker" => {
                    piulink_host_core::virtual_devices::install_virtual_microphone_guided()
                        .map_err(|e| format!("{e}"))?;
                }
                "createVdd" => {
                    piulink_host_core::virtual_devices::set_vdd_enabled_elevated(true)
                        .map_err(|e| format!("启用虚拟屏失败：{e}"))?;
                }
                "disableVdd" => {
                    piulink_host_core::virtual_devices::set_vdd_enabled(false)
                        .map_err(|e| format!("关闭虚拟屏失败：{e}"))?;
                }
                "openVddReleases" => {
                    let _ = std::process::Command::new("cmd")
                        .creation_flags(CREATE_NO_WINDOW)
                        .args([
                            "/C",
                            "start",
                            "",
                            piulink_host_core::official_links::VIRTUAL_DISPLAY_DRIVER_RELEASES,
                        ])
                        .spawn()
                        .map_err(|e| format!("打开 MttVDD 下载页失败：{e}"))?;
                }
                "openMicDriverPage" | "openSpeakerDriverPage" => {
                    let _ = std::process::Command::new("cmd")
                        .creation_flags(CREATE_NO_WINDOW)
                        .args([
                            "/C",
                            "start",
                            "",
                            piulink_host_core::official_links::VB_CABLE_DOWNLOAD,
                        ])
                        .spawn()
                        .map_err(|e| format!("打开 VB-Cable 虚拟音频驱动下载页失败：{e}"))?;
                }
                "openVigemReleases" => {
                    let _ = std::process::Command::new("cmd")
                        .creation_flags(CREATE_NO_WINDOW)
                        .args([
                            "/C",
                            "start",
                            "",
                            piulink_host_core::official_links::VIGEMBUS_RELEASES,
                        ])
                        .spawn()
                        .map_err(|e| format!("打开 ViGEmBus 驱动下载页失败：{e}"))?;
                }
                "openSoundSettings" => {
                    let _ = std::process::Command::new("cmd")
                        .creation_flags(CREATE_NO_WINDOW)
                        .args(["/C", "start", "", "ms-settings:sound"])
                        .spawn()
                        .map_err(|e| format!("打开 Windows 声音设置失败：{e}"))?;
                }
                "openHostLogs" => {
                    let dir = std::env::var_os("LOCALAPPDATA")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| PathBuf::from("."))
                        .join("ATIPiu Labs")
                        .join("PiuLink Host")
                        .join("logs");
                    std::fs::create_dir_all(&dir)
                        .map_err(|e| format!("无法创建或访问被控端日志目录：{e}"))?;
                    std::process::Command::new("explorer.exe")
                        .arg(&dir)
                        .spawn()
                        .map_err(|e| format!("打开被控端日志目录失败：{e}"))?;
                }
                "openInbox" => {
                    let saved = super::host_config::load_local_file_inbox();
                    let dir = if !saved.is_empty() {
                        PathBuf::from(saved)
                    } else {
                        let pref = HostConfig::default().load_preferences().file_inbox;
                        let pref = pref.trim();
                        if !pref.is_empty() {
                            PathBuf::from(pref)
                        } else {
                            std::env::var_os("USERPROFILE")
                                .map(PathBuf::from)
                                .unwrap_or_else(|| PathBuf::from("."))
                                .join("Downloads")
                                .join("PiuLink")
                        }
                    };
                    std::fs::create_dir_all(&dir)
                        .map_err(|e| format!("无法创建或访问收件目录：{e}"))?;
                    std::process::Command::new("explorer.exe")
                        .arg(&dir)
                        .spawn()
                        .map_err(|e| format!("打开收件目录失败：{e}"))?;
                }
                "recoverWindows" | "repairDesktop"
                | "enableSsh" | "disableSsh" | "disconnectStream" | "openWebAccess"
                | "openSendFiles" | "openHostConsole" => {
                    return Err("请先启动 PiuLink Host 后再执行此操作。".to_string());
                }
                _ => return Err(format!("不支持的服务操作：{action}")),
            }
            Ok(build_state())
        }
        Command::SetPublic { enabled, .. } => {
            set_host_public_enabled(*enabled)?;
            let _ = update_devices_json(|root| {
                if let Some(obj) = root.as_object_mut() {
                    obj.insert("PublicEnabled".to_string(), Value::Bool(*enabled));
                }
                Ok(())
            });
            Ok(build_state())
        }
        Command::ChangeDevice {
            fingerprint,
            action,
            ..
        } => {
            let path = devices_json_path().ok_or_else(|| "无法定位设备配置目录。".to_string())?;
            let changed = match apply_device_change(&path, fingerprint, *action) {
                Ok(changed) => changed,
                Err(err) => {
                    eprintln!("[piulink-client] ERROR: ChangeDevice IO failed: {err}");
                    return Err(err);
                }
            };
            let mut state = build_state();
            state.device_outcome = Some(if changed {
                DeviceOutcome::Changed
            } else {
                DeviceOutcome::Declined
            });
            Ok(state)
        }
        Command::SetHostPort { port, .. } => {
            HostConfig::default()
                .set_configured_http_port(*port)
                .map_err(|e| format!("保存端口设置失败：{e}"))?;
            Ok(build_state())
        }
        Command::SetPassword {
            current_password,
            new_password,
        } => {
            {
                let auth_arc = shared_authority()?;
                let mut auth = auth_arc
                    .lock()
                    .map_err(|_| "本机邀请状态锁已损坏。".to_string())?;
                auth.reload_from_disk();
                let res = match current_password.as_deref() {
                    Some(cur) => auth.set_password(Some(cur), new_password),
                    None => auth.set_password_local(new_password),
                };
                res.map_err(|e| format!("设置访问密码失败：{e}"))?;
                publish_authority_invite(&auth);
            }
            Ok(build_state())
        }
        Command::SetFileInbox { dir, .. } => {
            let trimmed = dir.trim();
            if trimmed.is_empty() {
                return Err("收件目录路径不能为空。".to_string());
            }
            if trimmed.chars().any(char::is_control) {
                return Err("收件目录路径包含无效控制字符。".to_string());
            }
            std::fs::create_dir_all(trimmed)
                .map_err(|e| format!("无法创建或访问收件目录：{e}"))?;
            update_host_prefs(|hp| hp.file_inbox = trimmed.to_string())?;
            Ok(build_state())
        }
        Command::SetRendezvousServers(servers) => {
            {
                let auth_arc = shared_authority()?;
                let mut auth = auth_arc
                    .lock()
                    .map_err(|_| "本机邀请状态锁已损坏。".to_string())?;
                auth.reload_from_disk();
                auth.set_rendezvous_servers(servers.clone())
                    .map_err(|e| format!("保存打洞服务器失败：{e}"))?;
                publish_authority_invite(&auth);
            }
            Ok(build_state())
        }
    }
}

pub(super) fn is_stream_host_listening(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(180)).is_ok()
}

fn build_state() -> State {
    let cfg = HostConfig::default();
    let host_port = cfg.get_configured_http_port();
    let host_prefs = cfg.load_preferences();
    let expected_host_id = cfg.read_host_unique_id();
    let engine_probe = piulink_host_core::service_control::probe_local_stream_engine(
        host_port,
        expected_host_id.as_deref(),
    );
    let stream_port_listening = engine_probe.verified;
    let svc_snap = piulink_host_core::service_control::guardian_check();
    let stream_service_running = svc_snap.installed
        && svc_snap.state == piulink_host_core::service_control::ServiceRunState::Running;
    let stream_engine_issue = engine_probe.conflict_detail.or_else(|| {
        if stream_service_running && !engine_probe.verified && !engine_probe.worker_process_running
        {
            Some("串流引擎进程 piulink-stream-host.exe 未启动".to_string())
        } else {
            None
        }
    });
    let stream_service_state = Some(if svc_snap.installed {
        format!("{:?}", svc_snap.state)
    } else {
        "NotInstalled".to_string()
    });
    let service_stopped = svc_snap.installed
        && svc_snap.state == piulink_host_core::service_control::ServiceRunState::Stopped;
    let selected_lang = if host_prefs.language.trim().is_empty() {
        load_tray_prefs().language
    } else {
        host_prefs.language.clone()
    };
    let vdev = piulink_host_core::virtual_devices::VirtualDeviceManager::new(
        cfg.root_dir.join("virtual-devices-state.json"),
        vec![cfg.root_dir.join("drivers")],
    )
    .probe();
    let has_physical_display = piulink_host_core::companion::has_active_physical_display();
    let display_ready =
        piulink_host_core::companion::is_host_display_ready(has_physical_display, vdev.vdd_installed);
    let ready = display_ready && stream_service_running && stream_port_listening;
    let companion_listening = is_stream_host_listening(piulink_host_core::config::COMPANION_PORT);
    let file_transfer_listening =
        is_stream_host_listening(piulink_host_core::config::FILE_TRANSFER_PORT);
    let mut state = State {
        ready,
        service_stopped,
        stream_service_running,
        stream_service_state,
        stream_port_listening,
        stream_engine_issue,
        host_daemon_connected: false,
        public_enabled: host_prefs.public_enabled,
        host_port,
        addresses: piulink_host_core::diagnostics::detect_lan_ipv4(),
        companion_listening,
        file_transfer_listening,
        has_physical_display,
        display_ready,
        auto_start: host_prefs.auto_start && is_registry_autostart_enabled(),
        silent_start: effective_silent_start(),
        recover_windows: host_prefs.recover_windows,
        exclusive_display: host_prefs.exclusive_display,
        smart_display: host_prefs.smart_display,
        static_low_hz: host_prefs.static_low_hz,
        session_guardian: host_prefs.session_guardian,
        auto_unlock_enabled: host_prefs.auto_unlock_enabled,
        vdd_installed: vdev.vdd_installed,
        vdd_enabled: vdev.vdd_enabled,
        vdd_status: vdev.vdd_status,
        mic_ready: vdev.mic_ready,
        mic_has_package: vdev.mic_has_package,
        mic_status: vdev.mic_status,
        speaker_ready: vdev.speaker_ready,
        speaker_has_package: vdev.speaker_has_package,
        speaker_status: vdev.speaker_status,
        vigembus_installed: Some(vdev.vigembus_installed),
        file_inbox: host_prefs.file_inbox.clone(),
        languages: Some(Languages {
            selected: selected_lang,
            options: vec![
                LanguageOption {
                    code: "system".to_string(),
                    display_name: "跟随系统".to_string(),
                },
                LanguageOption {
                    code: "zh-CN".to_string(),
                    display_name: "简体中文".to_string(),
                },
                LanguageOption {
                    code: "en-US".to_string(),
                    display_name: "English".to_string(),
                },
            ],
        }),
        ..State::default()
    };

    if let Some(root) = read_devices_json() {
        state.host_fingerprint = root
            .get("HostKey")
            .and_then(Value::as_str)
            .map(|s| s.to_string());
        if let Some(arr) = root.get("Devices").and_then(Value::as_array) {
            let mut parsed = Vec::with_capacity(arr.len());
            for item in arr {
                let fp = item
                    .get("KeyFingerprint")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if fp.len() != 64 {
                    continue;
                }
                parsed.push(AuthorizedDevice {
                    fingerprint: fp,
                    name: item
                        .get("Name")
                        .and_then(Value::as_str)
                        .unwrap_or("已配对设备")
                        .to_string(),
                    trusted: item
                        .get("Trusted")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    last_connected: item
                        .get("LastConnected")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                });
            }
            state.authorized_device_count = Some(parsed.len() as u32);
            state.devices = Some(parsed);
        }
    }

    if let Some(invite) = read_prelogin_invite() {
        state.enabled = invite.enabled;
        if invite.enabled {
            if let Ok(arc) = shared_authority() {
                ensure_invite_runner_started(&arc);
            }
        }
        if state.host_fingerprint.is_none() {
            state.host_fingerprint = invite.host_fingerprint;
        }
        state.link = invite
            .invite_link
            .filter(|s| !s.trim().is_empty())
            .map(Zeroizing::new);
    }
    if let Ok(arc) = shared_authority() {
        if let Ok(mut guard) = arc.lock() {
            guard.reload_from_disk();
            let _ = guard.maybe_rotate_expired_temp_password();
            state.has_password = guard.has_password();
            state.remote_code = guard.remote_code();
            state.temp_password = guard.temp_password();
            state.temp_password_rotation_mode =
                guard.temp_password_rotation_mode().as_str().to_string();
            state.temp_password_rotation_minutes = guard.temp_password_rotation_minutes();
            state.temp_password_updated_at_epoch_secs = guard.temp_password_updated_at_epoch_secs();
            state.rendezvous_servers = guard.rendezvous_servers();
        } else {
            state.rendezvous_servers =
                piulink_host_core::access_authority::default_rendezvous_servers();
        }
    } else {
        state.rendezvous_servers =
            piulink_host_core::access_authority::default_rendezvous_servers();
    }
    state
}

fn local_piulink_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("PiuLink"))
}

fn devices_json_path() -> Option<PathBuf> {
    Some(local_piulink_dir()?.join("Access").join("devices-v1.json"))
}

fn prelogin_invite_path() -> Option<PathBuf> {
    Some(local_piulink_dir()?.join("RustHost").join("prelogin-invite.json"))
}

fn tray_prefs_path() -> Option<PathBuf> {
    Some(local_piulink_dir()?.join("Client").join("tray-prefs.json"))
}

fn read_devices_json() -> Option<Value> {
    let path = devices_json_path()?;
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()
}

fn update_devices_json(f: impl FnOnce(&mut Value) -> Result<(), String>) -> Result<(), String> {
    let path = devices_json_path().ok_or_else(|| "无法定位设备配置目录。".to_string())?;
    update_devices_json_at(&path, f)
}

fn update_devices_json_at(
    path: &std::path::Path,
    f: impl FnOnce(&mut Value) -> Result<(), String>,
) -> Result<(), String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("读取设备配置失败：{e}"))?;
    let mut root: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("解析设备配置失败：{e}"))?;
    f(&mut root)?;
    let encoded =
        serde_json::to_string_pretty(&root).map_err(|e| format!("序列化设备配置失败：{e}"))?;
    crate::devices::write_text_atomic(path, &encoded).map_err(|e| format!("保存设备配置失败：{e}"))
}

fn apply_device_change(
    path: &std::path::Path,
    fingerprint: &str,
    action: DeviceAction,
) -> Result<bool, String> {
    let mut changed = false;
    update_devices_json_at(path, |root| {
        let Some(devices) = root.get_mut("Devices").and_then(Value::as_array_mut) else {
            return Ok(());
        };
        match action {
            DeviceAction::Trust => {
                for item in devices.iter_mut() {
                    if item.get("KeyFingerprint").and_then(Value::as_str) == Some(fingerprint) {
                        if let Some(obj) = item.as_object_mut() {
                            obj.insert("Trusted".to_string(), Value::Bool(true));
                            changed = true;
                        }
                    }
                }
            }
            DeviceAction::RevokeTrust => {
                for item in devices.iter_mut() {
                    if item.get("KeyFingerprint").and_then(Value::as_str) == Some(fingerprint) {
                        if let Some(obj) = item.as_object_mut() {
                            obj.insert("Trusted".to_string(), Value::Bool(false));
                            changed = true;
                        }
                    }
                }
            }
            DeviceAction::Remove => {
                let before = devices.len();
                devices.retain(|item| {
                    item.get("KeyFingerprint").and_then(Value::as_str) != Some(fingerprint)
                });
                changed = devices.len() != before;
            }
        }
        Ok(())
    })?;
    Ok(changed)
}

static AUTHORITY: OnceLock<Arc<Mutex<DeviceAccessAuthority>>> = OnceLock::new();
static INVITE_RUNNER: OnceLock<Mutex<Option<DirectInviteRunner>>> = OnceLock::new();

fn shared_authority() -> Result<Arc<Mutex<DeviceAccessAuthority>>, String> {
    if let Some(auth) = AUTHORITY.get() {
        return Ok(auth.clone());
    }
    let loaded = DeviceAccessAuthority::open_default()
        .map_err(|e| format!("初始化本机邀请凭据失败：{e}"))?;
    let arc = Arc::new(Mutex::new(loaded));
    let _ = AUTHORITY.set(arc.clone());
    Ok(AUTHORITY.get().cloned().unwrap_or(arc))
}

fn ensure_invite_runner_started(authority: &Arc<Mutex<DeviceAccessAuthority>>) {
    let runner_lock = INVITE_RUNNER.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = runner_lock.lock() {
        if guard.is_none() {
            let Some(root_dir) = local_piulink_dir().map(|d| d.join("RustHost")) else {
                return;
            };
            let direct_exe = std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent()?.parent().map(|r| r.join("PiuLink Host").join("piulink-direct.exe")))
                .unwrap_or_else(|| PathBuf::from("piulink-direct.exe"));
            *guard = Some(DirectInviteRunner::spawn(
                authority.clone(),
                root_dir,
                direct_exe,
            ));
        }
    }
}

fn publish_authority_invite(authority: &DeviceAccessAuthority) {
    let Some(path) = prelogin_invite_path() else {
        return;
    };
    let bridge = PreloginInviteBridge::new(path);
    let _ = bridge.publish(
        &authority.host_id().to_string(),
        authority.host_fingerprint(),
        authority.invite_link(),
    );
}

fn update_host_prefs(
    f: impl FnOnce(&mut piulink_host_core::config::HostPreferences),
) -> Result<(), String> {
    let cfg = HostConfig::default();
    let mut prefs = cfg.load_preferences();
    f(&mut prefs);
    cfg.save_preferences(&prefs)
        .map_err(|e| format!("保存本机配置失败：{e}"))
}

fn set_host_public_enabled(enabled: bool) -> Result<(), String> {
    update_host_prefs(|prefs| prefs.public_enabled = enabled)
        .map_err(|_| "保存公网直连设置失败。".to_string())
}

fn ensure_invite_link(rotate: bool) -> Result<(), String> {
    let _ = set_host_public_enabled(true);
    let arc = shared_authority()?;
    {
        let mut guard = arc.lock().map_err(|_| "邀请状态锁异常。".to_string())?;
        guard.reload_from_disk();
        if rotate {
            guard.rotate_invite()
        } else {
            guard.enable_invite()
        }
        .map_err(|e| format!("生成邀请链接失败：{e}"))?;
        publish_authority_invite(&guard);
    }
    ensure_invite_runner_started(&arc);
    Ok(())
}

fn disable_invite_link() -> Result<(), String> {
    let arc = shared_authority()?;
    let mut guard = arc.lock().map_err(|_| "邀请状态锁异常。".to_string())?;
    guard.reload_from_disk();
    guard
        .disable_invite()
        .map_err(|e| format!("关闭邀请失败：{e}"))?;
    publish_authority_invite(&guard);
    Ok(())
}

fn read_prelogin_invite() -> Option<PreloginInviteFile> {
    let path = prelogin_invite_path()?;
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()
}

fn load_tray_prefs_from(path: &std::path::Path) -> TrayPrefs {
    let Ok(raw) = fs::read_to_string(path) else {
        return TrayPrefs::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn load_tray_prefs() -> TrayPrefs {
    let Some(path) = tray_prefs_path() else {
        return TrayPrefs::default();
    };
    load_tray_prefs_from(&path)
}

/// Canonical single source of truth for `silentStart` across UI state, `autoStart` sync,
/// and startup registry reconciliation:
/// - Reads `host-prefs.json` whenever it exists on disk (respecting explicit `silentStart`
///   without being overridden by a missing or stale `tray-prefs.json`).
/// - Falls back to `tray-prefs.json` only when `host-prefs.json` does not exist.
fn effective_silent_start_with(
    host_cfg: &HostConfig,
    tray_path: Option<&std::path::Path>,
) -> bool {
    if let Ok(raw) = fs::read_to_string(host_cfg.preferences_path()) {
        if let Ok(json) = serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) {
            if let Some(explicit) = json.get("silentStart").and_then(Value::as_bool) {
                return explicit;
            }
        }
    }
    tray_path
        .map(load_tray_prefs_from)
        .unwrap_or_default()
        .silent_start
}

pub(super) fn effective_silent_start() -> bool {
    let host_cfg = HostConfig::default();
    let tray_path = tray_prefs_path();
    effective_silent_start_with(&host_cfg, tray_path.as_deref())
}

fn save_tray_prefs(prefs: &TrayPrefs) -> Result<(), String> {
    let path = tray_prefs_path().ok_or_else(|| "无法定位托盘配置目录。".to_string())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败：{e}"))?;
    }
    let body = serde_json::to_string_pretty(prefs).map_err(|e| format!("序列化失败：{e}"))?;
    crate::devices::write_text_atomic(&path, &body).map_err(|e| format!("写入托盘配置失败：{e}"))
}

#[cfg(test)]
fn wait_for_service_stopped_with(
    mut poll_state: impl FnMut() -> piulink_host_core::service_control::ServiceRunState,
    timeout: Duration,
    interval: Duration,
) -> Result<(), String> {
    use piulink_host_core::service_control::ServiceRunState;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match poll_state() {
            ServiceRunState::Stopped | ServiceRunState::NotInstalled => return Ok(()),
            _ => {}
        }
        if std::time::Instant::now() >= deadline {
            return Err("等待流媒体服务停止超时，请稍后重试。".to_string());
        }
        std::thread::sleep(interval);
    }
}

pub(super) fn is_registry_autostart_enabled() -> bool {
    piulink_host_core::local_access::query_windows_autostart(RUN_VALUE).unwrap_or(false)
}

fn client_autostart_command_line(silent: bool) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("获取程序路径失败：{e}"))?;
    Ok(if silent {
        format!("\"{}\" --silent", exe.display())
    } else {
        format!("\"{}\"", exe.display())
    })
}

pub(super) fn sync_client_autostart(enabled: bool, silent: bool) -> Result<(), String> {
    let cmd = if enabled {
        client_autostart_command_line(silent)?
    } else {
        String::new()
    };
    piulink_host_core::local_access::set_windows_autostart(RUN_VALUE, enabled, &cmd)
        .map_err(|e| format!("写入开机启动注册表失败：{e}"))?;
    piulink_host_core::local_access::clear_legacy_windows_autostart();
    if !enabled {
        let _ = piulink_host_core::local_access::set_windows_autostart(
            piulink_host_core::local_access::AUTOSTART_VALUE_NAME,
            false,
            "",
        );
    }
    Ok(())
}

pub(super) fn sync_client_silent_pref(silent: bool) -> Result<(), String> {
    let prev_prefs = load_tray_prefs();
    let prefs = TrayPrefs {
        silent_start: silent,
        language: prev_prefs.language.clone(),
    };
    save_tray_prefs(&prefs)?;
    if is_registry_autostart_enabled() {
        if let Err(err) = sync_client_autostart(true, silent) {
            let rollback_note = match save_tray_prefs(&prev_prefs) {
                Ok(()) => "已回滚托盘静默启动配置",
                Err(_) => "托盘静默启动配置回滚失败，请检查配置目录权限",
            };
            eprintln!(
                "[piulink-client] WARN: sync_client_silent_pref partial sync failed ({err}); {rollback_note}"
            );
            return Err(format!("更新开机启动参数失败（{rollback_note}）：{err}"));
        }
    }
    Ok(())
}

/// Ensures the desktop client's `HKCU\...\Run\PiuLink` startup entry is registered
/// on launch when `host-prefs.json` has `autoStart: true` (including fresh installs
/// where the MSI did not write HKCU Run). Only writes when the entry is absent or
/// points to a different executable, so an explicit Task Manager `StartupApproved`
/// disable is not silently overwritten on background launch.
pub(crate) fn ensure_client_autostart_on_launch() {
    if std::env::var_os("PIULINK_MATTE_SMOKE").is_some() {
        return;
    }
    let host_prefs = HostConfig::default().load_preferences();
    if !host_prefs.auto_start {
        return;
    }
    let silent = effective_silent_start();
    let Ok(desired_cmd) = client_autostart_command_line(silent) else {
        return;
    };
    let needs_register = match piulink_host_core::local_access::query_windows_autostart_raw(RUN_VALUE) {
        Ok(Some(existing)) => !existing.eq_ignore_ascii_case(&desired_cmd),
        _ => true,
    };
    if needs_register {
        let _ = sync_client_autostart(true, silent);
    } else {
        piulink_host_core::local_access::clear_legacy_windows_autostart();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_status_language_and_reveal_without_legacy_pipe_error() {
        for cmd in [
            Command::Status,
            Command::Devices,
            Command::Language,
            Command::RevealPassword,
        ] {
            let state = handle(&cmd).expect("direct engine command should succeed");
            assert_eq!(state.host_port, DEFAULT_HOST_PORT);
            assert!(state.languages.is_some());
        }
    }

    #[test]
    fn wait_for_service_stopped_polls_until_stopped_or_times_out() {
        use piulink_host_core::service_control::ServiceRunState;
        let mut states = vec![
            ServiceRunState::Running,
            ServiceRunState::StopPending,
            ServiceRunState::Stopped,
        ]
        .into_iter();
        let res = wait_for_service_stopped_with(
            || states.next().unwrap_or(ServiceRunState::Stopped),
            Duration::from_millis(500),
            Duration::from_millis(5),
        );
        assert!(res.is_ok());

        let timeout_res = wait_for_service_stopped_with(
            || ServiceRunState::StopPending,
            Duration::from_millis(30),
            Duration::from_millis(5),
        );
        assert!(timeout_res.is_err());
    }

    #[test]
    fn change_device_propagates_io_error_instead_of_declining() {
        let missing = std::env::temp_dir().join(format!(
            "piulink-missing-devices-{}.json",
            uuid::Uuid::new_v4()
        ));
        let err = apply_device_change(&missing, "A".repeat(64).as_str(), DeviceAction::Trust)
            .unwrap_err();
        assert!(
            err.contains("读取设备配置失败"),
            "expected IO error, got: {err}"
        );
    }

    #[test]
    fn change_device_returns_changed_or_false_on_valid_file() {
        let path = std::env::temp_dir().join(format!(
            "piulink-devices-{}.json",
            uuid::Uuid::new_v4()
        ));
        let fp = "A".repeat(64);
        let initial = serde_json::json!({
            "Devices": [
                { "KeyFingerprint": fp, "Name": "Tab", "Trusted": false }
            ]
        });
        fs::write(&path, serde_json::to_string(&initial).unwrap()).unwrap();

        assert!(apply_device_change(&path, &fp, DeviceAction::Trust).unwrap());
        assert!(!apply_device_change(&path, &"B".repeat(64), DeviceAction::Trust).unwrap());
        assert!(apply_device_change(&path, &fp, DeviceAction::Remove).unwrap());

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn silent_start_defaults_match_and_effective_helper_prefers_host_prefs() {
        use piulink_host_core::config::HostPreferences;

        // Default values must agree across HostPreferences and TrayPrefs.
        assert!(HostPreferences::default().silent_start);
        assert!(TrayPrefs::default().silent_start);
        assert_eq!(
            HostPreferences::default().silent_start,
            TrayPrefs::default().silent_start
        );

        let dir = std::env::temp_dir().join(format!(
            "piulink-silent-ssot-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        let host_cfg = HostConfig::new(dir.join("RustHost"));
        let tray_path = dir.join("Client").join("tray-prefs.json");

        // 1. Neither file exists -> defaults to true.
        assert!(effective_silent_start_with(&host_cfg, Some(&tray_path)));

        // 2. Only tray-prefs.json exists with silent_start=false -> respects tray-prefs.
        fs::create_dir_all(tray_path.parent().unwrap()).unwrap();
        fs::write(&tray_path, r#"{"silent_start":false}"#).unwrap();
        assert!(!effective_silent_start_with(&host_cfg, Some(&tray_path)));

        // 3. host-prefs.json exists with silentStart=false while tray-prefs.json is absent ->
        //    must respect host-prefs.json (false) instead of TrayPrefs::default() (true).
        let _ = fs::remove_file(&tray_path);
        fs::create_dir_all(&host_cfg.root_dir).unwrap();
        fs::write(host_cfg.preferences_path(), r#"{"silentStart":false}"#).unwrap();
        assert!(!effective_silent_start_with(&host_cfg, Some(&tray_path)));

        // 4. host-prefs.json exists with silentStart=true -> returns true even if tray-prefs.json disagrees.
        fs::write(&tray_path, r#"{"silent_start":false}"#).unwrap();
        fs::write(host_cfg.preferences_path(), r#"{"silentStart":true}"#).unwrap();
        assert!(effective_silent_start_with(&host_cfg, Some(&tray_path)));

        let _ = fs::remove_dir_all(&dir);
    }
}
