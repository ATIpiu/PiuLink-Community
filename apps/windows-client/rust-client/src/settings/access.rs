use super::system::{same_path, wide};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_ACCESS_DENIED, HANDLE},
    Security::{EqualSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER},
    Storage::FileSystem::{SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT},
    System::{
        Pipes::{GetNamedPipeServerProcessId, PeekNamedPipe, WaitNamedPipeW},
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{
            GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
            QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
};
use zeroize::Zeroizing;

const PIPE: &str = r"\\.\pipe\ATIPiuLabs.PiuLink.Host.LocalAccess.v1";
const LIMIT: usize = 16384;
const DEVICE_LIMIT: usize = 96 * 1024;
const MAX_DEVICES: usize = 128;

#[derive(Clone)]
pub(super) struct Target {
    host_exe: PathBuf,
    engine_exe: PathBuf,
}

impl Target {
    pub fn beside(executable: &Path) -> Option<Self> {
        let root = executable.parent()?.parent()?;
        let host_dir = root.join("PiuLink Host");
        Some(Self {
            host_exe: host_dir.join("PiuLink.Host.exe"),
            engine_exe: host_dir.join("engine").join("piulink-stream-host.exe"),
        })
    }

    pub fn is_installed(&self) -> bool {
        self.host_exe.is_file() || self.engine_exe.is_file()
    }

    fn use_direct_engine(&self) -> bool {
        !self.host_exe.is_file() && self.engine_exe.is_file()
    }

    pub fn request(&self, command: Command, stop: &AtomicBool) -> Result<State, String> {
        if !self.is_installed() {
            return Err("这台电脑没有安装 PiuLink 本机接收组件。".into());
        }
        if self.use_direct_engine() {
            return super::local_direct::handle(&command);
        }
        let budget = match &command {
            Command::Status | Command::Language => {
                if self.engine_exe.is_file()
                    && self.check_pipe_state() == ConnectFailure::NotRunning
                {
                    return super::local_direct::handle(&command);
                }
                Duration::from_secs(6)
            }
            Command::ChangeDevice { .. } | Command::HostAction { .. } | Command::RevealPassword => Duration::from_secs(105),
            Command::Enable | Command::Rotate => Duration::from_secs(22),
            _ => Duration::from_secs(12),
        };
        let deadline = Instant::now() + budget;
        let connect_deadline = if self.engine_exe.is_file() {
            (Instant::now() + Duration::from_millis(800)).min(deadline)
        } else {
            deadline
        };
        let mut pipe = match connect(connect_deadline, stop) {
            Ok(pipe) => pipe,
            Err(_) if self.engine_exe.is_file() && !stop.load(Ordering::Relaxed) => {
                return super::local_direct::handle(&command);
            }
            Err(err) => return Err(err),
        };
        verify_host(&pipe, &self.host_exe)?;
        let bytes = encode(&command)?;
        pipe.write_all(&(bytes.len() as u32).to_le_bytes())
            .and_then(|()| pipe.write_all(&bytes))
            .map_err(|_| "无法向本机接收服务发送请求。")?;

        let mut length = [0u8; 4];
        read(&mut pipe, &mut length, deadline, stop)?;
        let length = u32::from_le_bytes(length) as usize;
        if !(1..=command.reply_limit()).contains(&length) {
            return Err("本机接收服务返回了无效的消息长度。".into());
        }
        let mut response = Zeroizing::new(vec![0; length]);
        read(&mut pipe, &mut response, deadline, stop)?;
        decode(&response)
    }
}

pub(super) enum Command {
    Status,
    RevealPassword,
    Enable,
    Rotate,
    RotateTempPassword,
    SetTempPassword(Zeroizing<String>),
    SetTempPasswordRotation {
        mode: String,
        minutes: Option<u32>,
    },
    Disable,
    Approve(uuid::Uuid),
    RejectApproval(uuid::Uuid),
    Language,
    SetLanguage(String),
    Devices,
    ChangeDevice {
        fingerprint: String,
        action: DeviceAction,
        password: Option<Zeroizing<String>>,
    },
    SetPublic {
        enabled: bool,
        password: Option<Zeroizing<String>>,
    },
    SetPassword {
        current_password: Option<Zeroizing<String>>,
        new_password: Zeroizing<String>,
    },
    SetHostPort {
        port: Option<u16>,
        password: Option<Zeroizing<String>>,
    },
    SetHostPref {
        name: String,
        value: bool,
    },
    HostAction {
        action: String,
        password: Option<Zeroizing<String>>,
    },
    SetFileInbox {
        dir: String,
        password: Option<Zeroizing<String>>,
    },
    SetRendezvousServers(Vec<String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ConnectFailure {
    NotRunning,
    BusyOrTimeout,
    Other,
}

impl Target {
    pub fn check_pipe_state(&self) -> ConnectFailure {
        if !self.is_installed() {
            return ConnectFailure::NotRunning;
        }
        if self.use_direct_engine() {
            let port = piulink_host_core::config::HostConfig::default().get_configured_http_port();
            return if super::local_direct::is_stream_host_listening(port) {
                ConnectFailure::Other
            } else {
                ConnectFailure::NotRunning
            };
        }
        match OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS)
            .open(PIPE)
        {
            Ok(_) => ConnectFailure::Other,
            Err(error) if error.raw_os_error() == Some(231) => ConnectFailure::BusyOrTimeout,
            Err(error) if error.raw_os_error() == Some(2) => ConnectFailure::NotRunning,
            Err(_) => ConnectFailure::Other,
        }
    }
}

impl Command {
    fn reply_limit(&self) -> usize {
        match self {
            Self::Devices | Self::ChangeDevice { .. } => DEVICE_LIMIT,
            _ => LIMIT,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum DeviceAction {
    Trust,
    RevokeTrust,
    Remove,
}

impl DeviceAction {
    fn command(self) -> &'static str {
        match self {
            Self::Trust => "trustDevice",
            Self::RevokeTrust => "revokeDeviceTrust",
            Self::Remove => "removeDevice",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum DeviceOutcome {
    Changed,
    Declined,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AuthorizedDevice {
    pub fingerprint: String,
    pub name: String,
    pub trusted: bool,
    pub last_connected: String,
}

fn fingerprint_valid(fingerprint: &str) -> bool {
    fingerprint.len() == 64
        && fingerprint
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'A'..=b'F'))
}

fn default_display_ready() -> bool {
    true
}

fn default_auto_unlock_enabled() -> bool {
    true
}

#[derive(Default)]
pub(super) struct State {
    pub ready: bool,
    pub service_stopped: bool,
    pub stream_service_running: bool,
    pub stream_service_state: Option<String>,
    pub stream_port_listening: bool,
    pub stream_engine_issue: Option<String>,
    pub host_daemon_connected: bool,
    pub enabled: bool,
    pub link: Option<Zeroizing<String>>,
    pub approval: Option<Approval>,
    pub invitation_presentations: u64,
    pub languages: Option<Languages>,
    pub devices: Option<Vec<AuthorizedDevice>>,
    pub device_outcome: Option<DeviceOutcome>,
    pub has_password: bool,
    pub remote_code: String,
    pub temp_password: String,
    pub temp_password_rotation_mode: String,
    pub temp_password_rotation_minutes: u32,
    pub temp_password_updated_at_epoch_secs: u64,
    pub current_password: Option<Zeroizing<String>>,
    pub public_enabled: bool,
    pub host_port: u16,
    pub addresses: Vec<String>,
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
    pub rendezvous_servers: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct Languages {
    pub selected: String,
    pub options: Vec<LanguageOption>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LanguageOption {
    pub code: String,
    pub display_name: String,
}

#[derive(Deserialize)]
pub(super) struct Approval {
    #[serde(deserialize_with = "read_approval_id")]
    pub id: uuid::Uuid,
    pub label: String,
}

fn read_approval_id<'de, D: serde::Deserializer<'de>>(de: D) -> Result<uuid::Uuid, D::Error> {
    let id = String::deserialize(de)?;
    uuid::Uuid::parse_str(&id).map_err(serde::de::Error::custom)
}

#[derive(Deserialize)]
struct WireReply {
    version: u32,
    state: Option<WireState>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct WireState {
    ready: bool,
    #[serde(default, rename = "serviceStopped")]
    service_stopped: bool,
    enabled: bool,
    link: Option<String>,
    approval: Option<Approval>,
    #[serde(default, rename = "invitationPresentations")]
    invitation_presentations: u64,
    languages: Option<Languages>,
    devices: Option<Vec<AuthorizedDevice>>,
    #[serde(rename = "deviceOutcome")]
    device_outcome: Option<DeviceOutcome>,
    #[serde(default, rename = "hasPassword")]
    has_password: bool,
    #[serde(default, rename = "remoteCode")]
    remote_code: String,
    #[serde(default, rename = "tempPassword")]
    temp_password: String,
    #[serde(default, rename = "tempPasswordRotationMode")]
    temp_password_rotation_mode: String,
    #[serde(default, rename = "tempPasswordRotationMinutes")]
    temp_password_rotation_minutes: u32,
    #[serde(default, rename = "tempPasswordUpdatedAtEpochSecs")]
    temp_password_updated_at_epoch_secs: u64,
    #[serde(default, rename = "currentPassword")]
    current_password: Option<String>,
    #[serde(default, rename = "publicEnabled")]
    public_enabled: bool,
    #[serde(default, rename = "hostPort")]
    host_port: u16,
    #[serde(default)]
    addresses: Vec<String>,
    #[serde(default, rename = "hostFingerprint")]
    host_fingerprint: Option<String>,
    #[serde(default, rename = "authorizedDeviceCount")]
    authorized_device_count: Option<u32>,
    #[serde(default, rename = "autoStart")]
    auto_start: bool,
    #[serde(default, rename = "silentStart")]
    silent_start: bool,
    #[serde(default, rename = "recoverWindows")]
    recover_windows: bool,
    #[serde(default, rename = "exclusiveDisplay")]
    exclusive_display: bool,
    #[serde(default = "default_display_ready", rename = "smartDisplay")]
    smart_display: bool,
    #[serde(default, rename = "staticLowHz")]
    static_low_hz: bool,
    #[serde(default, rename = "sessionGuardian")]
    session_guardian: bool,
    #[serde(default = "default_auto_unlock_enabled", rename = "autoUnlockEnabled")]
    auto_unlock_enabled: bool,
    #[serde(default, rename = "vddInstalled")]
    vdd_installed: bool,
    #[serde(default, rename = "vddEnabled")]
    vdd_enabled: bool,
    #[serde(default, rename = "vddStatus")]
    vdd_status: String,
    #[serde(default = "default_display_ready", rename = "hasPhysicalDisplay")]
    has_physical_display: bool,
    #[serde(default = "default_display_ready", rename = "displayReady")]
    display_ready: bool,
    #[serde(default, rename = "micReady")]
    mic_ready: bool,
    #[serde(default, rename = "micHasPackage")]
    mic_has_package: bool,
    #[serde(default, rename = "micStatus")]
    mic_status: String,
    #[serde(default, rename = "speakerReady")]
    speaker_ready: bool,
    #[serde(default, rename = "speakerHasPackage")]
    speaker_has_package: bool,
    #[serde(default, rename = "speakerStatus")]
    speaker_status: String,
    #[serde(default, rename = "tailscaleReady")]
    tailscale_ready: bool,
    #[serde(default, rename = "tailscaleIp")]
    tailscale_ip: Option<String>,
    #[serde(default, rename = "sshRunning")]
    ssh_running: bool,
    #[serde(default, rename = "sshStatus")]
    ssh_status: String,
    #[serde(default, rename = "sshUsername")]
    ssh_username: String,
    #[serde(default, rename = "sshPort")]
    ssh_port: u16,
    #[serde(default, rename = "streamServiceRunning")]
    stream_service_running: Option<bool>,
    #[serde(default, rename = "streamServiceState")]
    stream_service_state: Option<String>,
    #[serde(default, rename = "streamPortListening")]
    stream_port_listening: Option<bool>,
    #[serde(default, rename = "streamEngineIssue")]
    stream_engine_issue: Option<String>,
    #[serde(default, rename = "activeStreamCount")]
    active_stream_count: u32,
    #[serde(default, rename = "activeStreamFingerprints")]
    active_stream_fingerprints: Vec<String>,
    #[serde(default, rename = "vigembusInstalled")]
    vigembus_installed: Option<bool>,
    #[serde(default, rename = "companionListening")]
    companion_listening: bool,
    #[serde(default, rename = "fileTransferListening")]
    file_transfer_listening: bool,
    #[serde(default, rename = "fileInbox")]
    file_inbox: String,
    #[serde(default, rename = "rendezvousServers")]
    rendezvous_servers: Vec<String>,
}

fn decode(response: &[u8]) -> Result<State, String> {
    let reply: WireReply =
        serde_json::from_slice(response).map_err(|_| "本机接收服务返回了无法读取的数据。")?;
    if reply.version != 1 {
        return Err("本机接收组件的版本不兼容，请修复整合版。".into());
    }
    let Some(state) = reply.state else {
        return Err(reply
            .error
            .unwrap_or_else(|| "本机接收服务未确认请求。".into()));
    };
    if state.link.as_ref().is_some_and(|link| {
        !state.enabled || link.len() > 3200 || link.chars().any(char::is_control)
    }) {
        return Err("本机接收服务返回的邀请链接无效。".into());
    }
    let approval = state.approval.filter(|approval| {
        !approval.id.is_nil()
            && !approval.label.is_empty()
            && approval.label.encode_utf16().count() <= 140
    });
    let languages = state.languages.filter(|list| {
        list.options.len() <= 40
            && list.options.iter().all(|item| {
                language_code(&item.code)
                    && !item.display_name.is_empty()
                    && item.display_name.encode_utf16().count() <= 60
                    && !item.display_name.chars().any(char::is_control)
            })
            && list
                .options
                .iter()
                .any(|item| item.code.eq_ignore_ascii_case(&list.selected))
    });
    if let Some(devices) = &state.devices {
        let mut fingerprints = HashSet::new();
        if devices.len() > MAX_DEVICES
            || devices.iter().any(|device| {
                !fingerprint_valid(&device.fingerprint)
                    || !fingerprints.insert(device.fingerprint.as_str())
                    || device.name.trim().is_empty()
                    || device.name.encode_utf16().count() > 80
                    || time::OffsetDateTime::parse(
                        &device.last_connected,
                        &time::format_description::well_known::Rfc3339,
                    )
                    .is_err()
            })
        {
            return Err("本机接收组件返回的授权设备清单无效。".into());
        }
    }
    if state.device_outcome.is_some() && state.devices.is_none() {
        return Err("本机接收组件没有返回授权设备清单。".into());
    }
    if state.host_port != 0 && !(1024..=65514).contains(&state.host_port) {
        return Err("本机接收组件返回的端口无效。".into());
    }
    let stream_port_listening = state.stream_port_listening.unwrap_or(state.ready);
    let stream_service_running = state.stream_service_running.unwrap_or(state.ready);
    let service_stopped = state.service_stopped
        || matches!(state.stream_service_state.as_deref(), Some("Stopped"))
        || (state.stream_service_running == Some(false)
            && !matches!(
                state.stream_service_state.as_deref(),
                Some("StartPending" | "NotInstalled")
            ));
    Ok(State {
        ready: state.ready,
        service_stopped,
        stream_service_running,
        stream_service_state: state.stream_service_state,
        stream_port_listening,
        stream_engine_issue: state.stream_engine_issue,
        host_daemon_connected: true,
        enabled: state.enabled,
        link: state.link.map(Zeroizing::new),
        approval,
        invitation_presentations: state.invitation_presentations,
        languages,
        devices: state.devices,
        device_outcome: state.device_outcome,
        has_password: state.has_password,
        remote_code: state.remote_code,
        temp_password: state.temp_password,
        temp_password_rotation_mode: if state.temp_password_rotation_mode.trim().is_empty() {
            "afterUse".to_string()
        } else {
            state.temp_password_rotation_mode
        },
        temp_password_rotation_minutes: if state.temp_password_rotation_minutes == 0 {
            30
        } else {
            state.temp_password_rotation_minutes
        },
        temp_password_updated_at_epoch_secs: state.temp_password_updated_at_epoch_secs,
        current_password: state
            .current_password
            .filter(|pwd| !pwd.is_empty())
            .map(Zeroizing::new),
        public_enabled: state.public_enabled,
        host_port: state.host_port,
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
        ssh_port: state.ssh_port,
        active_stream_count: state.active_stream_count,
        active_stream_fingerprints: state.active_stream_fingerprints,
        vigembus_installed: state.vigembus_installed,
        companion_listening: state.companion_listening,
        file_transfer_listening: state.file_transfer_listening,
        file_inbox: state.file_inbox,
        rendezvous_servers: state.rendezvous_servers,
    })
}

#[derive(Serialize)]
struct WireRequest<'a> {
    version: u32,
    command: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    approval: Option<String>,
    #[serde(rename = "languageCode", skip_serializing_if = "Option::is_none")]
    language_code: Option<&'a str>,
    #[serde(rename = "deviceFingerprint", skip_serializing_if = "Option::is_none")]
    device_fingerprint: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<&'a str>,
    #[serde(rename = "newPassword", skip_serializing_if = "Option::is_none")]
    new_password: Option<&'a str>,
    #[serde(rename = "publicEnabled", skip_serializing_if = "Option::is_none")]
    public_enabled: Option<bool>,
    #[serde(rename = "hostPort", skip_serializing_if = "Option::is_none")]
    host_port: Option<u16>,
    #[serde(rename = "prefName", skip_serializing_if = "Option::is_none")]
    pref_name: Option<&'a str>,
    #[serde(rename = "prefValue", skip_serializing_if = "Option::is_none")]
    pref_value: Option<bool>,
    #[serde(rename = "actionName", skip_serializing_if = "Option::is_none")]
    action_name: Option<&'a str>,
    #[serde(rename = "fileInbox", skip_serializing_if = "Option::is_none")]
    file_inbox: Option<&'a str>,
    #[serde(rename = "rendezvousServers", skip_serializing_if = "Option::is_none")]
    rendezvous_servers: Option<&'a [String]>,
    #[serde(rename = "tempPasswordRotationMode", skip_serializing_if = "Option::is_none")]
    temp_password_rotation_mode: Option<&'a str>,
    #[serde(rename = "tempPasswordRotationMinutes", skip_serializing_if = "Option::is_none")]
    temp_password_rotation_minutes: Option<u32>,
}

fn language_code(code: &str) -> bool {
    (1..=16).contains(&code.len())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn encode(command: &Command) -> Result<Zeroizing<Vec<u8>>, String> {
    let mut request = WireRequest {
        version: 1,
        command: "",
        name: None,
        approval: None,
        language_code: None,
        device_fingerprint: None,
        password: None,
        new_password: None,
        public_enabled: None,
        host_port: None,
        pref_name: None,
        pref_value: None,
        action_name: None,
        file_inbox: None,
        rendezvous_servers: None,
        temp_password_rotation_mode: None,
        temp_password_rotation_minutes: None,
    };
    request.command = match command {
        Command::Status => "status",
        Command::RevealPassword => "revealPassword",
        Command::Language => "language",
        Command::Devices => "devices",
        Command::ChangeDevice {
            fingerprint,
            action,
            password,
        } => {
            if !fingerprint_valid(fingerprint) {
                return Err("请选择有效的设备标识。".into());
            }
            request.device_fingerprint = Some(fingerprint);
            request.password = password.as_ref().map(|p| p.as_str()).filter(|p| !p.is_empty());
            action.command()
        }
        Command::SetPublic { enabled, password } => {
            request.public_enabled = Some(*enabled);
            request.password = password.as_ref().map(|p| p.as_str()).filter(|p| !p.is_empty());
            "setPublic"
        }
        Command::SetPassword {
            current_password,
            new_password,
        } => {
            let len = new_password.chars().count();
            if !(8..=128).contains(&len)
                || new_password.chars().all(char::is_whitespace)
                || new_password.chars().any(char::is_control)
            {
                return Err("请输入 8 到 128 个字符的连接密码，不能全为空白或包含控制字符。".into());
            }
            request.password = current_password
                .as_ref()
                .map(|p| p.as_str())
                .filter(|p| !p.is_empty());
            request.new_password = Some(new_password.as_str());
            "setPassword"
        }
        Command::SetHostPort { port, password } => {
            request.host_port = Some(port.unwrap_or(0));
            request.password = password.as_ref().map(|p| p.as_str()).filter(|p| !p.is_empty());
            "setHostPort"
        }
        Command::SetHostPref { name, value } => {
            request.pref_name = Some(name.as_str());
            request.pref_value = Some(*value);
            "setHostPref"
        }
        Command::SetRendezvousServers(servers) => {
            request.rendezvous_servers = Some(servers.as_slice());
            "setRendezvousServers"
        }
        Command::HostAction { action, password } => {
            request.action_name = Some(action.as_str());
            request.password = password.as_ref().map(|p| p.as_str()).filter(|p| !p.is_empty());
            "hostAction"
        }
        Command::SetFileInbox { dir, password } => {
            request.file_inbox = Some(dir.as_str());
            request.password = password.as_ref().map(|p| p.as_str()).filter(|p| !p.is_empty());
            "setFileInbox"
        }
        Command::SetLanguage(code) if language_code(code) => {
            request.language_code = Some(code);
            "setLanguage"
        }
        Command::SetLanguage(_) => return Err("请选择本机服务支持的语言。".into()),
        Command::Enable => "enableInvite",
        Command::Rotate => "rotateInvite",
        Command::RotateTempPassword => "rotateTempPassword",
        Command::SetTempPassword(password) => {
            if password.trim().is_empty() {
                return Err("请输入新的临时密码（4-32 位）。".into());
            }
            request.new_password = Some(password.as_str());
            "setTempPassword"
        }
        Command::SetTempPasswordRotation { mode, minutes } => {
            request.temp_password_rotation_mode = Some(mode.as_str());
            request.temp_password_rotation_minutes = *minutes;
            "setTempPasswordRotation"
        }
        Command::Disable => "disableInvite",
        Command::Approve(id) => {
            if id.is_nil() {
                return Err("请选择正在等待批准的请求。".into());
            }
            request.approval = Some(id.to_string());
            "approve"
        }
        Command::RejectApproval(id) => {
            if id.is_nil() {
                return Err("请选择正在等待批准的请求。".into());
            }
            request.approval = Some(id.to_string());
            "rejectApproval"
        }
    };
    serde_json::to_vec(&request)
        .map(Zeroizing::new)
        .map_err(|_| "无法生成本机操作请求。".into())
}

fn connect(deadline: Instant, stop: &AtomicBool) -> Result<File, String> {
    let name = wide(PIPE);
    loop {
        ensure_active(deadline, stop)?;
        match OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS)
            .open(PIPE)
        {
            Ok(file) => return Ok(file),
            Err(error) if matches!(error.raw_os_error(), Some(2 | 231)) => {
                unsafe { WaitNamedPipeW(name.as_ptr(), 100) };
                thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                return Err("无法访问本机接收组件。请返回安装该组件的 Windows 用户会话。".into())
            }
        }
    }
}

fn verify_host(pipe: &File, expected: &Path) -> Result<(), String> {
    let invalid = |reason: &str| {
        crate::settings::record_event_detail("host.local_access.verify_failed", reason);
        "无法验证本机接收服务的 Windows 用户和程序路径。".to_owned()
    };
    unsafe {
        let mut id = 0;
        if GetNamedPipeServerProcessId(pipe.as_raw_handle().cast(), &mut id) == 0 || id == 0 {
            return Err(invalid(&format!(
                "GetNamedPipeServerProcessId failed: err={} pid={id}",
                GetLastError()
            )));
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if process.is_null() {
            return Err(invalid(&format!(
                "OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, pid={id}) failed: err={}",
                GetLastError()
            )));
        }
        let process = OwnedHandle::from_raw_handle(process.cast());
        let mut our_session = 0;
        let mut theirs = 0;
        if ProcessIdToSessionId(GetCurrentProcessId(), &mut our_session) == 0
            || ProcessIdToSessionId(id, &mut theirs) == 0
            || our_session != theirs
        {
            return Err(invalid(&format!(
                "session mismatch: client_si={our_session} host_si={theirs} pid={id}"
            )));
        }
        let mut path = vec![0u16; 32768];
        let mut length = path.len() as u32;
        if QueryFullProcessImageNameW(
            process.as_raw_handle().cast(),
            0,
            path.as_mut_ptr(),
            &mut length,
        ) == 0
        {
            return Err(invalid(&format!(
                "QueryFullProcessImageNameW(pid={id}) failed: err={}",
                GetLastError()
            )));
        }
        let actual = PathBuf::from(std::ffi::OsString::from_wide(&path[..length as usize]));
        if !same_path(&actual, expected) {
            return Err(invalid(&format!(
                "path mismatch: actual={} expected={}",
                actual.display(),
                expected.display()
            )));
        }
        if !same_user_or_elevated(process.as_raw_handle().cast(), GetCurrentProcess()) {
            return Err(invalid(&format!(
                "user mismatch: pid={id} err={}",
                GetLastError()
            )));
        }
    }
    Ok(())
}

unsafe fn same_user_or_elevated(peer: HANDLE, current: HANDLE) -> bool {
    let user = |process| -> Result<Vec<usize>, u32> {
        let mut token = null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return Err(GetLastError());
        }
        let token = OwnedHandle::from_raw_handle(token.cast());
        let mut size = 0u32;
        GetTokenInformation(
            token.as_raw_handle().cast(),
            TokenUser,
            null_mut(),
            0,
            &mut size,
        );
        if size < std::mem::size_of::<TOKEN_USER>() as u32 || size > 4096 {
            return Err(GetLastError());
        }
        let mut buffer = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
        if GetTokenInformation(
            token.as_raw_handle().cast(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size,
            &mut size,
        ) == 0
        {
            return Err(GetLastError());
        }
        Ok(buffer)
    };
    let peer_token = match user(peer) {
        Ok(token) => token,
        // Medium-IL Client cannot query a same-user elevated (High-IL) Host token;
        // Host's PipeOptions.CurrentUserOnly ACL, same login session, and exact
        // executable path verification already bound the peer identity.
        Err(ERROR_ACCESS_DENIED) => return true,
        Err(_) => return false,
    };
    let Ok(current_token) = user(current) else {
        return false;
    };
    EqualSid(
        (*peer_token.as_ptr().cast::<TOKEN_USER>()).User.Sid,
        (*current_token.as_ptr().cast::<TOKEN_USER>()).User.Sid,
    ) != 0
}

fn read(
    file: &mut File,
    mut output: &mut [u8],
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<(), String> {
    while !output.is_empty() {
        ensure_active(deadline, stop)?;
        let mut available = 0u32;
        if unsafe {
            PeekNamedPipe(
                file.as_raw_handle().cast(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            return Err("本机接收服务未确认操作。请核对两端状态后再重试。".into());
        }
        if available == 0 {
            thread::sleep(Duration::from_millis(35));
            continue;
        }
        let length = output.len().min(available as usize);
        file.read_exact(&mut output[..length])
            .map_err(|_| "无法读取本机接收服务结果。")?;
        output = &mut output[length..];
    }
    Ok(())
}

fn ensure_active(deadline: Instant, stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::Relaxed) {
        Err("操作已取消。".into())
    } else if Instant::now() >= deadline {
        Err("等待本机接收组件超时。请确认它已启动，再刷新状态。".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_the_hosts_language_catalog_and_checks_selection_codes() {
        let result = decode(
            br#"{"version":1,"state":{"ready":false,"enabled":false,"languages":{"selected":"en-US","options":[{"code":"system","displayName":"System"},{"code":"en-US","displayName":"English"}]}}}"#,
        )
        .unwrap()
        .languages
        .unwrap();
        assert_eq!(result.selected, "en-US");
        assert_eq!(result.options[1].display_name, "English");
        let request = encode(&Command::SetLanguage("en-US".into())).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&request).unwrap()["languageCode"],
            "en-US"
        );
        assert!(encode(&Command::SetLanguage("en/US".into())).is_err());
    }

    #[test]
    fn roundtrips_the_current_user_protocol() {
        let status: serde_json::Value =
            serde_json::from_slice(&encode(&Command::Status).unwrap()).unwrap();
        assert_eq!(status["command"], "status");
        let reveal: serde_json::Value = serde_json::from_slice(&encode(&Command::RevealPassword).unwrap()).unwrap();
        assert_eq!(reveal, serde_json::json!({"version":1,"command":"revealPassword"}));
        let request = Command::SetPublic {
            enabled: true,
            password: Some(Zeroizing::new("secret123".into())),
        };
        let row: serde_json::Value = serde_json::from_slice(&encode(&request).unwrap()).unwrap();
        assert_eq!(row["command"], "setPublic");
        assert_eq!(row["publicEnabled"], true);
        assert_eq!(row["password"], "secret123");
        assert!(encode(&Command::Approve(uuid::Uuid::nil())).is_err());
        assert!(encode(&Command::RejectApproval(uuid::Uuid::nil())).is_err());
        let sample_id = uuid::Uuid::new_v4();
        let reject_row: serde_json::Value =
            serde_json::from_slice(&encode(&Command::RejectApproval(sample_id)).unwrap()).unwrap();
        assert_eq!(reject_row["command"], "rejectApproval");
        assert_eq!(reject_row["approval"], sample_id.to_string());
        let state = decode(br#"{"version":1,"state":{"ready":true,"enabled":false}}"#).unwrap();
        assert!(state.ready);
        assert!(state.link.is_none());
        assert!(decode(
            br#"{"version":1,"state":{"ready":true,"enabled":false,"link":"should-not-exist"}}"#
        )
        .is_err());
        assert!(decode(br#"{"version":2,"state":{"ready":true,"enabled":false}}"#).is_err());
    }

    #[test]
    fn authorized_device_commands_use_only_the_confirmable_fingerprint() {
        let fingerprint = "AB".repeat(32);
        for (action, command) in [
            (DeviceAction::Trust, "trustDevice"),
            (DeviceAction::RevokeTrust, "revokeDeviceTrust"),
            (DeviceAction::Remove, "removeDevice"),
        ] {
            let request = Command::ChangeDevice {
                fingerprint: fingerprint.clone(),
                action,
                password: None,
            };
            let value: serde_json::Value =
                serde_json::from_slice(&encode(&request).unwrap()).unwrap();
            assert_eq!(value["command"], command);
            assert_eq!(value["deviceFingerprint"], fingerprint);
            assert_eq!(value.as_object().unwrap().len(), 3);
            assert_eq!(request.reply_limit(), DEVICE_LIMIT);
        }
        assert!(encode(&Command::ChangeDevice {
            fingerprint: "ab".repeat(32),
            action: DeviceAction::Trust,
            password: None,
        })
        .is_err());
        assert_eq!(Command::Status.reply_limit(), LIMIT);
    }

    #[test]
    fn rejects_duplicate_or_incomplete_authorized_device_responses() {
        let device = serde_json::json!({
            "fingerprint": "F".repeat(64),
            "name": "测试设备",
            "trusted": false,
            "lastConnected": "2026-12-03T11:15:00+08:00"
        });
        let response = |devices: serde_json::Value, outcome: &str| {
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "state": {
                    "ready": false,
                    "enabled": false,
                    "devices": devices,
                    "deviceOutcome": outcome,
                }
            }))
            .unwrap()
        };

        let bytes = response(serde_json::json!([device.clone()]), "declined");
        let state = decode(&bytes).unwrap();
        assert_eq!(state.device_outcome, Some(DeviceOutcome::Declined));
        assert_eq!(state.devices.unwrap().len(), 1);
        let bytes = response(serde_json::json!([device.clone(), device]), "changed");
        assert!(decode(&bytes).is_err());
        let bytes = response(serde_json::Value::Null, "changed");
        assert!(decode(&bytes).is_err());
    }

    #[test]
    fn validates_the_actual_named_pipe_server_identity_before_sending() {
        use windows_sys::Win32::{
            Foundation::INVALID_HANDLE_VALUE,
            Storage::FileSystem::PIPE_ACCESS_DUPLEX,
            System::Pipes::{
                CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
                PIPE_WAIT,
            },
        };
        let name = format!(
            r"\\.\pipe\ATIPiuLabs.PiuLink.SettingsTest.{}",
            uuid::Uuid::new_v4()
        );
        let raw = unsafe {
            CreateNamedPipeW(
                wide(&name).as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                100,
                std::ptr::null(),
            )
        };
        assert_ne!(raw, INVALID_HANDLE_VALUE);
        let _server = unsafe { OwnedHandle::from_raw_handle(raw.cast()) };
        let client = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&name)
            .unwrap();
        let expected = std::env::current_exe().unwrap();
        assert!(verify_host(&client, &expected).is_ok());
        assert!(verify_host(&client, &expected.with_file_name("UnexpectedHost.exe")).is_err());
        let verbatim = PathBuf::from(format!(r"\\?\{}", expected.display()));
        assert!(same_path(&verbatim, &expected));
        assert!(same_path(&expected, &verbatim));
    }

    #[test]
    fn host_settings_every_tab_button_serializes_valid_local_access_request() {
        let pwd = Some(Zeroizing::new("StrongPass!2026".to_string()));
        let fp = "A1".repeat(32);

        // HomeHostCard buttons
        for (cmd, expected) in [
            (Command::Status, "status"),
            (Command::Enable, "enableInvite"),
            (Command::Rotate, "rotateInvite"),
            (Command::RotateTempPassword, "rotateTempPassword"),
            (Command::Disable, "disableInvite"),
            (Command::RevealPassword, "revealPassword"),
            (Command::Language, "language"),
            (Command::Devices, "devices"),
        ] {
            let v: serde_json::Value = serde_json::from_slice(&encode(&cmd).unwrap()).unwrap();
            assert_eq!(v["version"], 1);
            assert_eq!(v["command"], expected);
        }

        // Approve pending host connection
        let approval_id = uuid::Uuid::new_v4();
        let approve_json: serde_json::Value =
            serde_json::from_slice(&encode(&Command::Approve(approval_id)).unwrap()).unwrap();
        assert_eq!(approve_json["command"], "approve");
        assert_eq!(approve_json["approval"], approval_id.to_string());

        // HostSettingsTab::Security — password & authorized devices
        let set_pwd: serde_json::Value = serde_json::from_slice(
            &encode(&Command::SetPassword {
                current_password: None,
                new_password: Zeroizing::new("NewHostPwd!99".into()),
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(set_pwd["command"], "setPassword");
        assert_eq!(set_pwd["newPassword"], "NewHostPwd!99");
        assert!(encode(&Command::SetPassword {
            current_password: None,
            new_password: Zeroizing::new("short".into()),
        })
        .is_err());
        assert!(encode(&Command::SetPassword {
            current_password: None,
            new_password: Zeroizing::new("        ".into()),
        })
        .is_err());
        assert!(encode(&Command::SetPassword {
            current_password: None,
            new_password: Zeroizing::new("bad\npassword".into()),
        })
        .is_err());

        for (action, expected_cmd) in [
            (DeviceAction::Trust, "trustDevice"),
            (DeviceAction::RevokeTrust, "revokeDeviceTrust"),
            (DeviceAction::Remove, "removeDevice"),
        ] {
            let v: serde_json::Value = serde_json::from_slice(
                &encode(&Command::ChangeDevice {
                    fingerprint: fp.clone(),
                    action,
                    password: pwd.clone(),
                })
                .unwrap(),
            )
            .unwrap();
            assert_eq!(v["command"], expected_cmd);
            assert_eq!(v["deviceFingerprint"], fp);
            assert_eq!(v["password"], "StrongPass!2026");
        }

        // HostSettingsTab::DisplayRuntime — every toggle pref
        for pref in [
            "autoStart",
            "silentStart",
            "recoverWindows",
            "sessionGuardian",
            "autoUnlockEnabled",
            "exclusiveDisplay",
            "smartDisplay",
        ] {
            for val in [false, true] {
                let v: serde_json::Value = serde_json::from_slice(
                    &encode(&Command::SetHostPref {
                        name: pref.to_string(),
                        value: val,
                    })
                    .unwrap(),
                )
                .unwrap();
                assert_eq!(v["command"], "setHostPref");
                assert_eq!(v["prefName"], pref);
                assert_eq!(v["prefValue"], val);
            }
        }

        // HostSettingsTab::Network — public toggle & custom/default port
        let pub_on: serde_json::Value = serde_json::from_slice(
            &encode(&Command::SetPublic {
                enabled: true,
                password: pwd.clone(),
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(pub_on["command"], "setPublic");
        assert_eq!(pub_on["publicEnabled"], true);

        let port_custom: serde_json::Value = serde_json::from_slice(
            &encode(&Command::SetHostPort {
                port: Some(48999),
                password: pwd.clone(),
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(port_custom["command"], "setHostPort");
        assert_eq!(port_custom["hostPort"], 48999);

        let port_default: serde_json::Value = serde_json::from_slice(
            &encode(&Command::SetHostPort {
                port: None,
                password: pwd.clone(),
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(port_default["command"], "setHostPort");
        assert_eq!(port_default["hostPort"], 0);

        // HostSettingsTab::Security / DisplayRuntime / Network / FilesService — every hostAction button
        for action in [
            "refreshStatus",
            "openHostConsole",
            "createVdd",
            "disableVdd",
            "wingetVdd",
            "openVddReleases",
            "recoverWindows",
            "repairDesktop",
            "disconnectStream",
            "installMic",
            "installSpeaker",
            "openMicDriverPage",
            "openSpeakerDriverPage",
            "openVigemReleases",
            "openSoundSettings",
            "enableSsh",
            "disableSsh",
            "openWebAccess",
            "openSendFiles",
            "openInbox",
            "openHostLogs",
        ] {
            let v: serde_json::Value = serde_json::from_slice(
                &encode(&Command::HostAction {
                    action: action.to_string(),
                    password: pwd.clone(),
                })
                .unwrap(),
            )
            .unwrap();
            assert_eq!(v["command"], "hostAction");
            assert_eq!(v["actionName"], action);
            assert_eq!(v["password"], "StrongPass!2026");
        }

        // HostSettingsTab::FilesService — setLanguage for every supported matte-ui locale
        for spec in piulink_matte_ui::i18n::supported_languages() {
            let v: serde_json::Value = serde_json::from_slice(
                &encode(&Command::SetLanguage(spec.code.clone())).unwrap(),
            )
            .unwrap();
            assert_eq!(v["command"], "setLanguage");
            assert_eq!(v["languageCode"], spec.code);
        }
    }

    #[test]
    fn decodes_stream_service_stopped_and_port_not_listening_states() {
        let stopped = decode(
            br#"{"version":1,"state":{"ready":false,"enabled":true,"streamServiceRunning":false,"streamServiceState":"Stopped","streamPortListening":false}}"#,
        )
        .unwrap();
        assert!(!stopped.ready);
        assert!(stopped.service_stopped);
        assert!(!stopped.stream_service_running);
        assert_eq!(stopped.stream_service_state.as_deref(), Some("Stopped"));
        assert!(!stopped.stream_port_listening);
        assert!(stopped.host_daemon_connected);

        let port_down = decode(
            br#"{"version":1,"state":{"ready":false,"enabled":true,"streamServiceRunning":true,"streamServiceState":"Running","streamPortListening":false}}"#,
        )
        .unwrap();
        assert!(!port_down.ready);
        assert!(!port_down.service_stopped);
        assert!(port_down.stream_service_running);
        assert_eq!(port_down.stream_service_state.as_deref(), Some("Running"));
        assert!(!port_down.stream_port_listening);
        assert!(port_down.host_daemon_connected);

        let not_installed = decode(
            br#"{"version":1,"state":{"ready":false,"enabled":false,"streamServiceRunning":false,"streamServiceState":"NotInstalled","streamPortListening":false}}"#,
        )
        .unwrap();
        assert!(!not_installed.ready);
        assert!(!not_installed.service_stopped);
        assert!(!not_installed.stream_service_running);
        assert_eq!(
            not_installed.stream_service_state.as_deref(),
            Some("NotInstalled")
        );
    }

    #[test]
    fn decodes_remote_code_and_temp_password_fields() {
        let with_codes = decode(
            br#"{"version":1,"state":{"ready":true,"enabled":true,"remoteCode":"482917305","tempPassword":"ab34cd"}}"#,
        )
        .unwrap();
        assert_eq!(with_codes.remote_code, "482917305");
        assert_eq!(with_codes.temp_password, "ab34cd");

        let legacy = decode(br#"{"version":1,"state":{"ready":true,"enabled":false}}"#).unwrap();
        assert!(legacy.remote_code.is_empty());
        assert!(legacy.temp_password.is_empty());
    }
}
