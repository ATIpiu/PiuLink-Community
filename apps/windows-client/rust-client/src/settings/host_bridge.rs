use super::access;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

#[derive(Clone, Default)]
pub(crate) struct LocalHostSummary {
    pub installed: bool,
    pub ready: bool,
    pub service_stopped: bool,
    pub stream_service_running: bool,
    pub stream_service_state: Option<String>,
    pub stream_port_listening: bool,
    pub stream_engine_issue: Option<String>,
    pub host_daemon_connected: bool,
    pub enabled: bool,
    pub link: Option<zeroize::Zeroizing<String>>,
    pub approval_id: Option<uuid::Uuid>,
    pub approval_label: Option<String>,
    pub has_password: bool,
    pub remote_code: String,
    pub temp_password: String,
    pub temp_password_rotation_mode: String,
    pub temp_password_rotation_minutes: u32,
    pub temp_password_updated_at_epoch_secs: u64,
    pub public_enabled: bool,
    pub host_port: u16,
    pub addresses: Vec<String>,
    #[allow(dead_code)]
    pub host_fingerprint: Option<String>,
    pub authorized_device_count: Option<u32>,
    pub auto_start: bool,
    pub silent_start: bool,
    pub recover_windows: bool,
    pub exclusive_display: bool,
    pub smart_display: bool,
    pub static_low_hz: bool,
    pub session_guardian: bool,
    pub auto_unlock_enabled: bool,
    pub vdd_installed: bool,
    pub vdd_enabled: bool,
    pub vdd_status: String,
    pub has_physical_display: bool,
    pub display_ready: bool,
    pub mic_ready: bool,
    pub mic_has_package: bool,
    pub mic_status: String,
    pub speaker_ready: bool,
    pub speaker_has_package: bool,
    pub speaker_status: String,
    pub tailscale_ready: bool,
    pub tailscale_ip: Option<String>,
    pub ssh_running: bool,
    pub ssh_status: String,
    pub ssh_username: String,
    pub ssh_port: u16,
    pub active_stream_count: u32,
    pub active_stream_fingerprints: Vec<String>,
    pub vigembus_installed: Option<bool>,
    pub companion_listening: bool,
    pub file_transfer_listening: bool,
    pub file_inbox: String,
    #[allow(dead_code)]
    pub rendezvous_servers: Vec<String>,
}

impl LocalHostSummary {
    fn from_state(state: access::State) -> Self {
        let (approval_id, approval_label) = match state.approval {
            Some(req) => (Some(req.id), Some(req.label)),
            None => (None, None),
        };
        Self {
            installed: true,
            ready: state.ready,
            service_stopped: state.service_stopped,
            stream_service_running: state.stream_service_running,
            stream_service_state: state.stream_service_state,
            stream_port_listening: state.stream_port_listening,
            stream_engine_issue: state.stream_engine_issue,
            host_daemon_connected: state.host_daemon_connected,
            enabled: state.enabled,
            link: state.link,
            approval_id,
            approval_label,
            has_password: state.has_password,
            remote_code: state.remote_code,
            temp_password: state.temp_password,
            temp_password_rotation_mode: state.temp_password_rotation_mode,
            temp_password_rotation_minutes: state.temp_password_rotation_minutes,
            temp_password_updated_at_epoch_secs: state.temp_password_updated_at_epoch_secs,
            public_enabled: state.public_enabled,
            host_port: if state.host_port == 0 {
                crate::devices::DEFAULT_PORT
            } else {
                state.host_port
            },
            addresses: state.addresses,
            host_fingerprint: state.host_fingerprint,
            authorized_device_count: state.authorized_device_count,
            auto_start: state.auto_start,
            silent_start: state.silent_start,
            recover_windows: state.recover_windows,
            exclusive_display: state.exclusive_display,
            smart_display: state.smart_display,
            static_low_hz: state.static_low_hz,
            session_guardian: state.session_guardian,
            auto_unlock_enabled: state.auto_unlock_enabled,
            vdd_installed: state.vdd_installed,
            vdd_enabled: state.vdd_enabled,
            vdd_status: state.vdd_status,
            has_physical_display: state.has_physical_display,
            display_ready: state.display_ready,
            mic_ready: state.mic_ready,
            mic_has_package: state.mic_has_package,
            mic_status: state.mic_status,
            speaker_ready: state.speaker_ready,
            speaker_has_package: state.speaker_has_package,
            speaker_status: state.speaker_status,
            tailscale_ready: state.tailscale_ready,
            tailscale_ip: state.tailscale_ip,
            ssh_running: state.ssh_running,
            ssh_status: state.ssh_status,
            ssh_username: state.ssh_username,
            ssh_port: if state.ssh_port == 0 { 22 } else { state.ssh_port },
            active_stream_count: state.active_stream_count,
            active_stream_fingerprints: state.active_stream_fingerprints,
            vigembus_installed: state.vigembus_installed.or_else(|| {
                #[cfg(windows)]
                {
                    Some(piulink_host_core::virtual_devices::vigembus_installed())
                }
                #[cfg(not(windows))]
                {
                    None
                }
            }),
            companion_listening: state.companion_listening,
            file_transfer_listening: state.file_transfer_listening,
            file_inbox: state.file_inbox,
            rendezvous_servers: state.rendezvous_servers,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostLanguageOption {
    pub code: String,
    pub display_name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HostLanguagesState {
    pub selected: String,
    pub options: Vec<HostLanguageOption>,
}

impl From<access::Languages> for HostLanguagesState {
    fn from(value: access::Languages) -> Self {
        Self {
            selected: value.selected,
            options: value
                .options
                .into_iter()
                .map(|o| HostLanguageOption {
                    code: o.code,
                    display_name: o.display_name,
                })
                .collect(),
        }
    }
}

pub(crate) fn local_host_installed(executable: &Path) -> bool {
    access::Target::beside(executable).is_some_and(|target| target.is_installed())
}

pub(crate) enum LocalHostPoll {
    Ready(LocalHostSummary),
    Offline(LocalHostSummary),
    TransientBusy,
}

pub(crate) fn query_local_access_summary(executable: &Path, stop: &AtomicBool) -> LocalHostPoll {
    let Some(target) = access::Target::beside(executable) else {
        return LocalHostPoll::Offline(LocalHostSummary::default());
    };
    if !target.is_installed() {
        return LocalHostPoll::Offline(LocalHostSummary::default());
    }
    match target.request(access::Command::Status, stop) {
        Ok(state) => LocalHostPoll::Ready(LocalHostSummary::from_state(state)),
        Err(_) => match target.check_pipe_state() {
            access::ConnectFailure::NotRunning => LocalHostPoll::Offline(LocalHostSummary {
                installed: true,
                ..LocalHostSummary::default()
            }),
            _ => LocalHostPoll::TransientBusy,
        },
    }
}

fn issue_and_poll_invite(
    executable: &Path,
    command: access::Command,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    let mut state = target.request(command, stop)?;
    for _ in 0..50 {
        if state.link.is_some() || stop.load(Ordering::Relaxed) {
            break;
        }
        thread::sleep(Duration::from_millis(120));
        if let Ok(next) = target.request(access::Command::Status, stop) {
            state = next;
        }
    }
    Ok(LocalHostSummary::from_state(state))
}

pub(crate) fn enable_local_invite(
    executable: &Path,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    issue_and_poll_invite(executable, access::Command::Enable, stop)
}

pub(crate) fn rotate_local_invite(
    executable: &Path,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    issue_and_poll_invite(executable, access::Command::Rotate, stop)
}

pub(crate) fn rotate_local_temp_password(
    executable: &Path,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    target
        .request(access::Command::RotateTempPassword, stop)
        .map(LocalHostSummary::from_state)
}

pub(crate) fn set_local_temp_password(
    executable: &Path,
    password: String,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    target
        .request(
            access::Command::SetTempPassword(zeroize::Zeroizing::new(password)),
            stop,
        )
        .map(LocalHostSummary::from_state)
}

pub(crate) fn set_local_temp_password_rotation(
    executable: &Path,
    mode: String,
    minutes: Option<u32>,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    target
        .request(
            access::Command::SetTempPasswordRotation { mode, minutes },
            stop,
        )
        .map(LocalHostSummary::from_state)
}

pub(crate) fn set_local_rendezvous_servers(
    executable: &Path,
    servers: Vec<String>,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    target
        .request(access::Command::SetRendezvousServers(servers), stop)
        .map(LocalHostSummary::from_state)
}

pub(crate) fn approve_local_request(
    executable: &Path,
    id: uuid::Uuid,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    target
        .request(access::Command::Approve(id), stop)
        .map(LocalHostSummary::from_state)
}

pub(crate) fn reject_local_request(
    executable: &Path,
    id: uuid::Uuid,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    target
        .request(access::Command::RejectApproval(id), stop)
        .map(LocalHostSummary::from_state)
}

pub(crate) fn disable_local_invite(
    executable: &Path,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    target
        .request(access::Command::Disable, stop)
        .map(LocalHostSummary::from_state)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AuthorizedDeviceSummary {
    pub fingerprint: String,
    pub name: String,
    pub trusted: bool,
    pub last_connected: String,
}

impl From<access::AuthorizedDevice> for AuthorizedDeviceSummary {
    fn from(d: access::AuthorizedDevice) -> Self {
        Self {
            fingerprint: d.fingerprint,
            name: d.name,
            trusted: d.trusted,
            last_connected: d.last_connected,
        }
    }
}

pub(crate) fn list_authorized_devices(
    executable: &Path,
    stop: &AtomicBool,
) -> Result<Vec<AuthorizedDeviceSummary>, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    let state = target.request(access::Command::Devices, stop)?;
    Ok(state
        .devices
        .unwrap_or_default()
        .into_iter()
        .map(AuthorizedDeviceSummary::from)
        .collect())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AuthorizedDeviceChange {
    pub devices: Vec<AuthorizedDeviceSummary>,
    pub declined: bool,
}

pub(crate) fn change_authorized_device(
    executable: &Path,
    fingerprint: &str,
    command: &str,
    password: Option<&str>,
    stop: &AtomicBool,
) -> Result<AuthorizedDeviceChange, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    let action = match command {
        "trustDevice" => access::DeviceAction::Trust,
        "revokeDeviceTrust" => access::DeviceAction::RevokeTrust,
        "removeDevice" => access::DeviceAction::Remove,
        _ => return Err("不支持的设备操作。".to_owned()),
    };
    let state = target.request(
        access::Command::ChangeDevice {
            fingerprint: fingerprint.to_owned(),
            action,
            password: password.map(|p| zeroize::Zeroizing::new(p.to_owned())),
        },
        stop,
    )?;
    let declined = matches!(state.device_outcome, Some(access::DeviceOutcome::Declined));
    let devices = state
        .devices
        .unwrap_or_default()
        .into_iter()
        .map(AuthorizedDeviceSummary::from)
        .collect();
    Ok(AuthorizedDeviceChange { devices, declined })
}

pub(crate) fn set_local_public(
    executable: &Path,
    enabled: bool,
    password: Option<&str>,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    target
        .request(
            access::Command::SetPublic {
                enabled,
                password: password.map(|p| zeroize::Zeroizing::new(p.to_owned())),
            },
            stop,
        )
        .map(LocalHostSummary::from_state)
}

pub(crate) fn reveal_local_password(executable: &Path, stop: &AtomicBool) -> Result<zeroize::Zeroizing<String>, String> {
    let target = access::Target::beside(executable)
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    target.request(access::Command::RevealPassword, stop)?.current_password
        .ok_or_else(|| "本机接收组件没有提供连接密码。".to_owned())
}

pub(crate) fn set_local_password(
    executable: &Path,
    current_password: Option<&str>,
    new_password: &str,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    target
        .request(
            access::Command::SetPassword {
                current_password: current_password.map(|p| zeroize::Zeroizing::new(p.to_owned())),
                new_password: zeroize::Zeroizing::new(new_password.to_owned()),
            },
            stop,
        )
        .map(LocalHostSummary::from_state)
}

pub(crate) fn set_local_host_port(
    executable: &Path,
    port: Option<u16>,
    password: Option<&str>,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    target
        .request(
            access::Command::SetHostPort {
                port,
                password: password.map(|p| zeroize::Zeroizing::new(p.to_owned())),
            },
            stop,
        )
        .map(LocalHostSummary::from_state)
}

fn apply_host_pref_with<T, F, G>(request: F, sync_local: G) -> Result<T, String>
where
    F: FnOnce() -> Result<T, String>,
    G: FnOnce(&mut T) -> Result<(), String>,
{
    let mut result = request()?;
    if let Err(err) = sync_local(&mut result) {
        eprintln!("[piulink-client] WARN: host pref updated, but local sync failed: {err}");
        return Err(format!("主机配置已更新，但本机启动项同步失败：{err}"));
    }
    Ok(result)
}

pub(crate) fn set_local_host_pref(
    executable: &Path,
    name: &str,
    value: bool,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    // Keep the desktop client's own HKCU\...\Run\PiuLink entry & tray-prefs in sync
    // only after the host accepts the preference change.
    apply_host_pref_with(
        || {
            target
                .request(
                    access::Command::SetHostPref {
                        name: name.to_owned(),
                        value,
                    },
                    stop,
                )
                .map(LocalHostSummary::from_state)
        },
        |summary| {
            match name {
                "autoStart" => {
                    let silent = super::local_direct::effective_silent_start();
                    super::local_direct::sync_client_autostart(value, silent)?;
                    summary.auto_start =
                        value && super::local_direct::is_registry_autostart_enabled();
                }
                "silentStart" => {
                    super::local_direct::sync_client_silent_pref(value)?;
                    summary.silent_start = value;
                }
                _ => {}
            }
            Ok(())
        },
    )
}

pub(crate) fn run_local_host_action(
    executable: &Path,
    action: &str,
    password: Option<&str>,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    target
        .request(
            access::Command::HostAction {
                action: action.to_owned(),
                password: password.map(|p| zeroize::Zeroizing::new(p.to_owned())),
            },
            stop,
        )
        .map(LocalHostSummary::from_state)
}

pub(crate) fn set_local_file_inbox(
    executable: &Path,
    dir: &str,
    password: Option<&str>,
    stop: &AtomicBool,
) -> Result<LocalHostSummary, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    target
        .request(
            access::Command::SetFileInbox {
                dir: dir.to_owned(),
                password: password.map(|p| zeroize::Zeroizing::new(p.to_owned())),
            },
            stop,
        )
        .map(LocalHostSummary::from_state)
}

pub(crate) fn local_host_languages(
    executable: &Path,
    stop: &AtomicBool,
) -> Result<HostLanguagesState, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    let state = target.request(access::Command::Language, stop)?;
    Ok(state.languages.map(HostLanguagesState::from).unwrap_or_default())
}

pub(crate) fn set_local_host_language(
    executable: &Path,
    code: &str,
    stop: &AtomicBool,
) -> Result<HostLanguagesState, String> {
    let target = access::Target::beside(executable)
        .filter(|t| t.is_installed())
        .ok_or_else(|| "这台电脑没有安装 PiuLink 本机接收组件。".to_owned())?;
    let state = target.request(access::Command::SetLanguage(code.to_owned()), stop)?;
    Ok(state.languages.map(HostLanguagesState::from).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_host_pref_syncs_only_after_request_succeeds() {
        let mut synced = false;
        let err = apply_host_pref_with(
            || Err::<(), String>("host rejected".into()),
            |_| {
                synced = true;
                Ok(())
            },
        );
        assert_eq!(err.unwrap_err(), "host rejected");
        assert!(!synced);

        let ok = apply_host_pref_with(
            || Ok::<u32, String>(1),
            |v| {
                synced = true;
                *v = 2;
                Ok(())
            },
        );
        assert_eq!(ok.unwrap(), 2);
        assert!(synced);
    }
}
