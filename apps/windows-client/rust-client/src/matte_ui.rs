use std::collections::BTreeSet;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc as std_mpsc, Arc, Mutex};
use std::time::Duration;

use dioxus::desktop::tao::platform::windows::WindowExtWindows;
use dioxus::desktop::tao::window::{Icon as TaoIcon, Theme};
use dioxus::desktop::{window, Config, LogicalSize, WindowBuilder, WindowCloseBehaviour};
use dioxus::prelude::*;
use tokio::sync::mpsc as tokio_mpsc;
use zeroize::{Zeroize, Zeroizing};
use uuid::Uuid;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_VendorMicrosoft,
    GUID_WICPixelFormat32bppRGBA, IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED,
};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND};
use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL,
};

use crate::commands::{
    Action, Answer, Application, Backend, Device, Display, Prompt, Reply, StreamSettings,
};
use crate::devices::routes::{self, HistoryEntry, RouteInfo, RouteKind};
use crate::matte_icons::{Icon, IconKind, PiuLinkMark};
use crate::matte_theme::{full_theme_css, MotionPreset, NavDirection};

static FULL_MATTE_CSS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let mut css = full_theme_css();
    css.push_str(
        "\n.p-auth-card{display:flex;flex-direction:column;gap:12px}\
         .p-auth-status-pill{display:inline-flex;align-items:center;justify-content:center;gap:8px;padding:9px 14px;border-radius:12px;background:var(--piu-glass-soft);border:1px solid var(--piu-glass-edge);font-size:13px;font-weight:500;color:var(--ink)}\
         .p-auth-host-badge{display:flex;align-items:center;gap:10px;padding:10px 12px;border-radius:12px;background:var(--piu-input-bg);border:1px solid var(--line)}\
         .p-auth-host-badge>span{min-width:0;flex:1}\
         .p-auth-host-badge strong{display:block;font-size:13.5px;color:var(--ink);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}\
         .p-auth-host-badge small{display:block;font-size:11.5px;color:var(--muted);margin-top:2px}\
         .p-auth-pwd-row{display:flex;flex-direction:column;gap:8px}\n",
    );
    css
});
use crate::native_files::{FileReceiver, FileSession};
use crate::settings::{self, AuthorizedDeviceSummary, LocalHostPoll, LocalHostSummary, UpdateRelease};
use crate::ssh::{self, HostKeyPin, Profile as SshProfile, Session as SshSession, Store as SshStore};
use crate::stream::{ReconfigureControl, RecoveryPeer};
use crate::window::{files, qr_import, wide};

const EMBEDDED_ICO: &[u8] = include_bytes!("../../../../assets/brand/exports/windows/piulink-host.ico");

const URL_GITHUB_REPO: &str = "https://github.com/ATIpiu/PiuLink-Community";
const URL_OFFICIAL_DOWNLOAD: &str = "https://blog.atipiu.org/piulink/";
const URL_QQ_GROUP: &str = "https://blog.atipiu.org/community/";
const URL_GITHUB_ISSUES: &str = "https://github.com/ATIpiu/PiuLink-Community/issues/new/choose";
const URL_BLOG: &str = "https://blog.atipiu.org/";
const URL_BILIBILI: &str = "https://space.bilibili.com/113593166";
const URL_XHS: &str = "https://www.xiaohongshu.com/user/profile/63610722000000001f01b8ac";
const URL_DOUYIN: &str = "https://www.douyin.com/user/MS4wLjABAAAAd4xTU3Y2zf-oWyxOcxvolhVusGsPYqmAVfRIlDwt38hJ6WEefz0eEJCE34MAHEtr";

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppFilter {
    All,
    Recent,
    Favorites,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsScope {
    Client,
    Host,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Locale {
    ZhCn,
    EnUs,
}

fn current_ui_locale(s: &MatteUiState) -> Locale {
    let selected = s.host_languages.selected.trim();
    if !selected.is_empty() && !selected.eq_ignore_ascii_case("system") {
        let resolved = piulink_matte_ui::i18n::resolve_language(selected);
        if resolved.code.starts_with("en") {
            return Locale::EnUs;
        }
        return Locale::ZhCn;
    }
    Locale::ZhCn
}

fn localize_host_error(msg: &str, locale: Locale) -> String {
    let trimmed = msg.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    match locale {
        Locale::ZhCn => {
            if lower.contains("host password is required for this operation") {
                "请先设置或输入本机访问密码后再执行此操作。".to_string()
            } else if lower.contains("current password is required") {
                "请输入当前本机访问密码。".to_string()
            } else if lower.contains("password must be 8 to 128 characters") {
                "访问密码长度须为 8 到 128 个字符，且不能包含控制字符。".to_string()
            } else if lower.contains("too many failed password attempts") {
                "密码错误次数过多，请等待 60 秒后再试。".to_string()
            } else if lower.contains("invalid password")
                || lower.contains("host password is incorrect")
            {
                "本机访问密码不正确，请重新输入。".to_string()
            } else if lower.contains("no host password is configured") {
                "尚未设置本机访问密码，请先设置访问密码。".to_string()
            } else if lower.contains("host password is not available in plaintext") {
                "当前密码无法明文查看，如需更换请直接设置新密码。".to_string()
            } else if lower.contains("unknown preference") {
                "当前被控端版本暂不支持该偏好项。".to_string()
            } else if lower.contains("unsupported localaccess protocol version") {
                "本机服务通信协议版本不兼容，请更新 PiuLink。".to_string()
            } else if lower.contains("no matching pending approval") {
                "未找到对应的待批准连接请求，可能已过期。".to_string()
            } else if lower.contains("host state lock poisoned") {
                "本机服务状态异常，请重启被控端服务后重试。".to_string()
            } else if lower.contains("timed out connecting to localaccess pipe")
                || lower.contains("failed to open localaccess pipe")
            {
                "连接本机被控服务超时，请确认被控端服务正在运行。".to_string()
            } else {
                trimmed.to_string()
            }
        }
        Locale::EnUs => {
            if lower.contains("host password is required for this operation") {
                "Host password is required for this operation.".to_string()
            } else if lower.contains("current password is required") {
                "Current password is required.".to_string()
            } else if lower.contains("password must be 8 to 128 characters") {
                "Password must be 8 to 128 characters without control characters.".to_string()
            } else if lower.contains("too many failed password attempts") {
                "Too many failed password attempts. Please wait 60 seconds and try again."
                    .to_string()
            } else if lower.contains("invalid password")
                || lower.contains("host password is incorrect")
            {
                "Host password is incorrect.".to_string()
            } else if lower.contains("no host password is configured") {
                "No host password is configured.".to_string()
            } else {
                trimmed.to_string()
            }
        }
    }
}

fn prompt_set_host_password_first(mut state: Signal<MatteUiState>, for_device_trust: bool) {
    let prompt = {
        let mut st = state.write();
        let locale = current_ui_locale(&st);
        let msg = match locale {
            Locale::ZhCn => {
                "请先设置本机访问密码，再开启远程邀请、P2P 直连或添加信任设备。".to_string()
            }
            Locale::EnUs => {
                "Please set a host password before enabling remote invites, P2P access, or trusted devices."
                    .to_string()
            }
        };
        st.local_host_error = msg.clone();
        if for_device_trust {
            st.auth_devices_error = msg.clone();
        }
        st.host_pwd_error.clear();
        st.host_pwd_confirm_disconnect = st.local_host.has_password
            || st.local_host.active_stream_count > 0
            || !st.local_host.ready;
        st.public_toggle_rev = st.public_toggle_rev.saturating_add(1);
        st.navigate_to_modal(ModalKind::HostPassword);
        msg
    };
    announce(state, prompt);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostSettingsTab {
    Security,
    VideoEncoder,
    DisplayRuntime,
    Network,
    FilesService,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Stream,
    Appearance,
    Diagnostics,
    Updates,
    Community,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NewConnTab {
    Invite,
    Manual,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ModalKind {
    None,
    NewConnection,
    Discovered,
    HistoryRoutes { profile_filter: Option<Uuid>, retry_reason: Option<String> },
    DeviceRoutes,
    EditDevice,
    UnlockCredential,
    AuthPrompt,
    Apps,
    Displays,
    Ssh,
    Transfer,
    Settings,
    HostPassword,
    About,
    RemoveDeviceConfirm,
    HostInviteQr,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TransferStatus {
    Sending,
    Done,
    Failed,
}

#[derive(Clone)]
struct TransferItem {
    id: u64,
    name: String,
    detail: String,
    progress: f64,
    status: TransferStatus,
}

struct PendingPrompt {
    prompt: Prompt,
    reply: Option<std_mpsc::Sender<Answer>>,
    password_input: Zeroizing<String>,
}

impl Drop for PendingPrompt {
    fn drop(&mut self) {
        self.password_input.zeroize();
        if let Some(tx) = self.reply.take() {
            let _ = tx.send(Answer {
                id: self.prompt.id,
                decision: "cancel",
                password: None,
                sequence: None,
                text: None,
                applied: false,
            });
        }
    }
}

struct ActiveFileReceiver {
    listener: FileReceiver,
    _route: Option<crate::invite::Route>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HostUpdateKind {
    General,
    Password,
    Public,
    Port,
}

enum RouteOpResult {
    Activated {
        routes: Vec<RouteInfo>,
        fixed: bool,
    },
    Removed {
        routes: Vec<RouteInfo>,
    },
    Added {
        routes: Vec<RouteInfo>,
    },
    FixedChanged {
        fixed: bool,
    },
}

enum UiEvent {
    OpenHostAccess,
    DevicesLoaded(Result<Vec<Device>, String>),
    Prompt(u64, Prompt, std_mpsc::Sender<Answer>),
    Status(u64, String),
    Activity(Device),
    StreamFinished {
        serial: u64,
        result: Result<Reply, String>,
    },
    ReconfigureSaved(Result<Reply, String>),
    ActionFinished(u64, Result<Reply, String>),
    RouteOpFinished {
        serial: u64,
        result: Result<RouteOpResult, String>,
    },
    QrImported(Result<qr_import::Import, &'static str>),
    LocalHost {
        gen: u64,
        poll: LocalHostPoll,
    },
    LocalInviteUpdated {
        result: Result<LocalHostSummary, String>,
        notice: &'static str,
    },
    AuthorizedDevicesLoaded {
        result: Result<Vec<AuthorizedDeviceSummary>, String>,
        notice: Option<&'static str>,
    },
    HostLanguagesLoaded {
        result: Result<settings::HostLanguagesState, String>,
        notice: Option<&'static str>,
    },
    LocalHostSettingsUpdated {
        kind: HostUpdateKind,
        result: Result<LocalHostSummary, String>,
        notice: &'static str,
        clear_passwords: bool,
    },
    FileStatus(Arc<AtomicBool>, String),
    FileProgress {
        id: u64,
        progress: f64,
        detail: String,
        status: TransferStatus,
    },
    ReceiverStarted {
        request: Arc<AtomicBool>,
        device_name: String,
        receiver: ActiveFileReceiver,
    },
    ReceiverError(Arc<AtomicBool>, String),
    SshOutput(u64, String),
    SshStatus {
        session: u64,
        connected: bool,
        message: String,
        trust_required: Option<(SshProfile, HostKeyPin)>,
    },
    SshPublicKey(Result<String, String>),
    LogsLoaded(Result<String, String>),
    DiagnosticsPreviewReady(String, Result<String, String>),
    DiagnosticsUploaded(Result<String, String>),
    SkillExported(Result<Option<String>, String>),
    TransferFilesPicked {
        target: String,
        paths: Result<Vec<PathBuf>, String>,
    },
    UpdateChecked(Result<Option<UpdateRelease>, String>),
    UpdatePrepared(Result<(String, settings::PreparedUpdate), String>),
    UpdateOpened(Result<(), String>),
    HostCodecModesLoaded {
        device_key: String,
        codec_modes: Option<u32>,
        gamepad_modes: Vec<&'static str>,
        displays: Option<Vec<Display>>,
    },
}

#[derive(Clone, Debug)]
struct ActiveStreamTarget {
    target: String,
    app: Application,
    privacy: bool,
    route_id: Option<Uuid>,
}

#[derive(Clone)]
struct ConcurrentStream {
    serial: u64,
    dest: ActiveStreamTarget,
    running: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    reconfigure: Arc<ReconfigureControl>,
}

enum PendingReconfigure {
    Saving {
        target: String,
        stream: Arc<ReconfigureControl>,
        cancel: Arc<AtomicBool>,
        privacy: bool,
    },
    Stopping {
        target: String,
        settings: StreamSettings,
        display: Option<String>,
        privacy: bool,
    },
}

const DEFAULT_RESOLUTIONS: &[&str] = &[
    "1280x720",
    "1920x1080",
    "1920x1200",
    "2560x1440",
    "2560x1600",
    "3440x1440",
    "3840x2160",
];
const DEFAULT_FPS_OPTIONS: &[u16] = &[30, 60, 90, 120, 144, 165];

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedDisplayCapabilities {
    active_display: Option<Display>,
    resolutions: Vec<String>,
    fps_options: Vec<u16>,
    scale_options: Vec<u16>,
    supports_display_scaling: bool,
    display_scaling_note: Option<&'static str>,
    supports_window_gathering: bool,
    window_gathering_note: Option<&'static str>,
}

fn parse_resolution_dims(value: &str) -> Option<(u32, u32)> {
    let (w, h) = value.split_once('x')?;
    Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))
}

fn resolve_display_capabilities(
    displays: &[Display],
    selected_display_id: Option<&str>,
    privacy_enabled: bool,
    current_resolution: &str,
    current_fps: u16,
    current_scale: u16,
) -> ResolvedDisplayCapabilities {
    let active_display = if displays.is_empty() {
        None
    } else if privacy_enabled {
        displays
            .iter()
            .find(|d| d.is_virtual && d.supports_exclusive_capture.unwrap_or(true))
            .cloned()
    } else if let Some(id) = selected_display_id.filter(|s| !s.is_empty()) {
        displays
            .iter()
            .find(|d| d.device_id.eq_ignore_ascii_case(id))
            .cloned()
    } else {
        displays
            .iter()
            .find(|d| d.is_primary && !d.is_virtual)
            .or_else(|| displays.iter().find(|d| !d.is_virtual))
            .or_else(|| displays.first())
            .cloned()
    };

    let mut resolutions: Vec<String> = if let Some(modes) = active_display
        .as_ref()
        .map(|d| &d.modes)
        .filter(|m| !m.is_empty())
    {
        let mut dims: Vec<(u32, u32)> = modes.iter().map(|m| (m.width, m.height)).collect();
        dims.sort();
        dims.dedup();
        dims.into_iter().map(|(w, h)| format!("{w}x{h}")).collect()
    } else {
        let mut list: Vec<String> = DEFAULT_RESOLUTIONS.iter().map(|s| (*s).to_string()).collect();
        if let Some((Some(w), Some(h))) = active_display.as_ref().map(|d| (d.width, d.height)) {
            let native = format!("{w}x{h}");
            if !list.iter().any(|r| r == &native) {
                list.push(native);
            }
        }
        list
    };
    if !current_resolution.trim().is_empty() && !resolutions.iter().any(|r| r == current_resolution) {
        resolutions.push(current_resolution.to_string());
    }

    let mut fps_options: Vec<u16> = if let Some(modes) = active_display
        .as_ref()
        .map(|d| &d.modes)
        .filter(|m| !m.is_empty())
    {
        let matched: Vec<u16> = if let Some((w, h)) = parse_resolution_dims(current_resolution) {
            let mut list: Vec<u16> = modes
                .iter()
                .filter(|m| m.width == w && m.height == h)
                .map(|m| m.fps)
                .collect();
            list.sort();
            list.dedup();
            list
        } else {
            Vec::new()
        };
        if !matched.is_empty() {
            matched
        } else {
            let mut all: Vec<u16> = modes.iter().map(|m| m.fps).collect();
            all.sort();
            all.dedup();
            all
        }
    } else {
        DEFAULT_FPS_OPTIONS.to_vec()
    };
    if current_fps > 0 && !fps_options.contains(&current_fps) {
        fps_options.push(current_fps);
        fps_options.sort();
        fps_options.dedup();
    }

    let mut scale_options: Vec<u16> = vec![0];
    if let Some(opts) = active_display
        .as_ref()
        .map(|d| &d.scale_options)
        .filter(|o| !o.is_empty())
    {
        for &opt in opts {
            if opt != 0
                && crate::profile_settings::StreamExtras::SCALES.contains(&opt)
                && !scale_options.contains(&opt)
            {
                scale_options.push(opt);
            }
        }
    }
    if scale_options.len() == 1 {
        for opt in crate::profile_settings::StreamExtras::SCALES {
            if opt != 0 && !scale_options.contains(&opt) {
                scale_options.push(opt);
            }
        }
    }
    if current_scale > 0 && !scale_options.contains(&current_scale) {
        scale_options.push(current_scale);
    }
    scale_options.sort();
    scale_options.dedup();

    let host_supports_scaling = active_display
        .as_ref()
        .and_then(|d| d.supports_display_scaling)
        .or_else(|| displays.first().and_then(|d| d.supports_display_scaling));
    let (supports_display_scaling, display_scaling_note) = if host_supports_scaling == Some(false) {
        (false, Some("当前被控端未启用或不支持远程显示缩放"))
    } else {
        (true, None)
    };

    let host_supports_gathering = active_display
        .as_ref()
        .and_then(|d| d.supports_window_gathering)
        .or_else(|| displays.first().and_then(|d| d.supports_window_gathering));
    let effective_virtual = privacy_enabled || active_display.as_ref().is_some_and(|d| d.is_virtual);
    let (supports_window_gathering, window_gathering_note) = if host_supports_gathering == Some(false) {
        (false, Some("当前远端主机版本不支持串流时自动归集窗口，请升级至最新 PiuLink 整合包"))
    } else if effective_virtual {
        (false, Some("虚拟屏 / 隐私屏模式不使用窗口归集"))
    } else {
        (true, None)
    };

    ResolvedDisplayCapabilities {
        active_display,
        resolutions,
        fps_options,
        scale_options,
        supports_display_scaling,
        display_scaling_note,
        supports_window_gathering,
        window_gathering_note,
    }
}

#[derive(Clone)]
struct SshInputChannel(tokio_mpsc::UnboundedSender<Vec<u8>>);

struct MatteUiState {
    exe_path: PathBuf,
    devices: Vec<Device>,
    selected_id: String,
    discovered: Vec<Device>,
    apps: Vec<Application>,
    app_host_id: Option<String>,
    apps_request_target: Option<String>,
    apps_target: Option<String>,
    app_filter: AppFilter,
    app_search: String,
    apps_loading: bool,
    displays: Vec<Display>,
    displays_loading: bool,
    displays_request_target: Option<String>,
    host_displays: std::collections::HashMap<String, Vec<Display>>,
    history_entries: Vec<HistoryEntry>,
    device_routes: Vec<RouteInfo>,
    device_routes_fixed: bool,
    route_add_addr: String,
    route_add_label: String,
    route_rename_id: Option<Uuid>,

    // Connection & Stream
    busy: bool,
    connect_serial: u64,
    connecting: bool,
    progress: f64,
    connection_text: String,
    error: String,
    active_cancel: Option<Arc<AtomicBool>>,
    active_reconfigure: Option<Arc<ReconfigureControl>>,
    active_stream: Option<Arc<AtomicBool>>,
    active_stream_dest: Option<ActiveStreamTarget>,
    live_streams: Vec<ConcurrentStream>,
    pending_reconfigure: Option<PendingReconfigure>,
    pending_prompt: Option<PendingPrompt>,
    route_op_busy: bool,
    route_op_serial: u64,
    route_op_cancel: Option<Arc<AtomicBool>>,

    // Add / Edit inputs
    new_conn_tab: NewConnTab,
    new_invite_input: String,
    new_manual_port: String,
    new_advanced_open: bool,
    new_name_input: String,
    new_addr_input: String,
    new_addr_error: String,
    invite_copied: bool,
    edit_name_input: String,
    edit_addr_input: String,
    edit_unlock_input: String,
    edit_error: String,

    // Modal, Navigation Motion & Menu
    modal: ModalKind,
    nav_dir: NavDirection,
    view_transition_gen: u64,
    tab_transition_gen: u64,
    menu_open: bool,
    settings_menu_open: bool,
    menu_pos: (f64, f64),

    // Local Host
    local_host: LocalHostSummary,
    local_host_gen: u64,
    local_host_gen_atomic: Arc<AtomicU64>,
    local_host_busy: bool,
    local_host_error: String,
    host_static_low_hz: bool,
    host_encoder_mode: String,
    public_toggle_rev: u64,
    host_new_pwd_input: String,
    host_pwd_error: String,
    host_pwd_confirm_disconnect: bool,
    host_port_custom_enabled: bool,
    host_port_toggle_rev: u64,
    host_port_input: String,
    host_port_dirty: bool,
    host_port_error: String,
    host_action_pwd_input: String,
    trust_pwd_target_fp: Option<String>,
    auth_devices: Vec<AuthorizedDeviceSummary>,
    auth_devices_loading: bool,
    auth_devices_error: String,

    // File Transfer & Receiver
    transfers: Vec<TransferItem>,
    transfer_serial: u64,
    file_picker_busy: bool,
    qr_import_busy: bool,
    receiver: Option<ActiveFileReceiver>,
    receiver_request: Option<Arc<AtomicBool>>,
    receiver_port: Option<u16>,
    receiver_device: String,

    // SSH
    ssh_device: String,
    ssh_serial: u64,
    ssh_host: String,
    ssh_port: String,
    ssh_user: String,
    ssh_connected: bool,
    ssh_connecting: bool,
    ssh_status: String,
    ssh_lines: Vec<String>,
    ssh_cmd: String,
    ssh_pending_trust: Option<(SshProfile, HostKeyPin)>,
    ssh_input_tx: Option<SshInputChannel>,
    ssh_cancel: Option<Arc<AtomicBool>>,

    // Settings
    settings_scope: SettingsScope,
    settings_tab: SettingsTab,
    host_tab: HostSettingsTab,
    host_languages: settings::HostLanguagesState,
    host_audio_exclude_input: String,
    host_engine_cfg: settings::HostEngineConfig,
    host_engine_fec_input: String,
    host_engine_ping_input: String,
    host_engine_error: String,
    host_file_inbox_input: String,
    host_file_inbox_dirty: bool,
    host_file_inbox_error: String,
    draft_settings: StreamSettings,
    draft_display: Option<String>,
    privacy_target: Option<String>,
    host_codec_modes: std::collections::HashMap<String, u32>,
    host_gamepad_modes: std::collections::HashMap<String, Vec<&'static str>>,
    custom_port_enabled: bool,
    custom_port_input: String,
    custom_port_error: String,
    rendezvous_servers_input: String,
    rendezvous_servers_feedback: String,
    rendezvous_servers_error: String,
    matte_theme: settings::MatteTheme,
    transparent: bool,
    reduced_motion: bool,
    logs_text: String,
    logs_loading: bool,
    diag_desc: String,
    diag_busy: bool,
    diag_result: String,
    diag_confirm_open: bool,
    diag_preview: String,
    skill_export_busy: bool,
    update_busy: bool,
    update_status: String,
    update_release: Option<UpdateRelease>,
    prepared_update: Option<settings::PreparedUpdate>,

    // Toast
    toast: String,
    toast_visible: bool,
    toast_serial: u64,

    // Event bus
    tx: tokio_mpsc::UnboundedSender<UiEvent>,
}

impl MatteUiState {
    fn new(exe_path: PathBuf, tx: tokio_mpsc::UnboundedSender<UiEvent>, open_host_on_start: bool) -> Self {
        let installed = settings::local_host_installed(&exe_path);
        let engine_cfg = settings::load_host_engine_config();
        let engine_fec_input = engine_cfg.fec_percentage.to_string();
        let engine_ping_input = engine_cfg.ping_timeout.to_string();
        let file_inbox_input = settings::load_local_file_inbox();
        Self {
            exe_path,
            devices: Vec::new(),
            selected_id: String::new(),
            discovered: Vec::new(),
            apps: Vec::new(),
            app_host_id: None,
            apps_request_target: None,
            apps_target: None,
            app_filter: AppFilter::All,
            app_search: String::new(),
            apps_loading: false,
            displays: Vec::new(),
            displays_loading: false,
            displays_request_target: None,
            host_displays: std::collections::HashMap::new(),
            history_entries: Vec::new(),
            device_routes: Vec::new(),
            device_routes_fixed: false,
            route_add_addr: String::new(),
            route_add_label: String::new(),
            route_rename_id: None,
            busy: false,
            connect_serial: 0,
            connecting: false,
            progress: 0.0,
            connection_text: String::new(),
            error: String::new(),
            active_cancel: None,
            active_reconfigure: None,
            active_stream: None,
            active_stream_dest: None,
            live_streams: Vec::new(),
            pending_reconfigure: None,
            pending_prompt: None,
            route_op_busy: false,
            route_op_serial: 0,
            route_op_cancel: None,
            new_conn_tab: NewConnTab::Invite,
            new_invite_input: String::new(),
            new_manual_port: String::new(),
            new_advanced_open: false,
            new_name_input: String::new(),
            new_addr_input: String::new(),
            new_addr_error: String::new(),
            invite_copied: false,
            edit_name_input: String::new(),
            edit_addr_input: String::new(),
            edit_unlock_input: String::new(),
            edit_error: String::new(),
            modal: if open_host_on_start {
                ModalKind::Settings
            } else {
                ModalKind::None
            },
            nav_dir: NavDirection::Forward,
            view_transition_gen: 0,
            tab_transition_gen: 0,
            menu_open: false,
            settings_menu_open: false,
            menu_pos: (560.0, 184.0),
            local_host: LocalHostSummary {
                installed,
                host_port: crate::devices::DEFAULT_PORT,
                ..LocalHostSummary::default()
            },
            local_host_gen: 0,
            local_host_gen_atomic: Arc::new(AtomicU64::new(0)),
            local_host_busy: false,
            local_host_error: String::new(),
            host_static_low_hz: true,
            host_encoder_mode: "auto".to_string(),
            public_toggle_rev: 0,
            host_new_pwd_input: String::new(),
            host_pwd_error: String::new(),
            host_pwd_confirm_disconnect: false,
            host_port_custom_enabled: false,
            host_port_toggle_rev: 0,
            host_port_input: crate::devices::DEFAULT_PORT.to_string(),
            host_port_dirty: false,
            host_port_error: String::new(),
            host_action_pwd_input: String::new(),
            trust_pwd_target_fp: None,
            auth_devices: Vec::new(),
            auth_devices_loading: false,
            auth_devices_error: String::new(),
            transfers: Vec::new(),
            transfer_serial: 0,
            file_picker_busy: false,
            qr_import_busy: false,
            receiver: None,
            receiver_request: None,
            receiver_port: None,
            receiver_device: String::new(),
            ssh_device: String::new(),
            ssh_serial: 0,
            ssh_host: String::new(),
            ssh_port: "22".to_string(),
            ssh_user: String::new(),
            ssh_connected: false,
            ssh_connecting: false,
            ssh_status: String::new(),
            ssh_lines: vec![
                "PiuLink SSH · 真实设备密钥会话".to_string(),
                "请确认地址、端口与用户名，点击「连接终端」建立加密会话。".to_string(),
            ],
            ssh_cmd: String::new(),
            ssh_pending_trust: None,
            ssh_input_tx: None,
            ssh_cancel: None,
            settings_scope: if open_host_on_start {
                SettingsScope::Host
            } else {
                SettingsScope::Client
            },
            settings_tab: SettingsTab::Stream,
            host_tab: HostSettingsTab::Security,
            host_languages: settings::HostLanguagesState::default(),
            host_audio_exclude_input: load_audio_exclude_processes(),
            host_engine_cfg: engine_cfg,
            host_engine_fec_input: engine_fec_input,
            host_engine_ping_input: engine_ping_input,
            host_engine_error: String::new(),
            host_file_inbox_input: file_inbox_input,
            host_file_inbox_dirty: false,
            host_file_inbox_error: String::new(),
            draft_settings: crate::devices::load_default_stream_settings(),
            draft_display: None,
            privacy_target: None,
            host_codec_modes: std::collections::HashMap::new(),
            host_gamepad_modes: std::collections::HashMap::new(),
            custom_port_enabled: crate::devices::custom_port().is_some(),
            custom_port_input: crate::devices::configured_default_port().to_string(),
            custom_port_error: String::new(),
            rendezvous_servers_input: crate::devices::load_rendezvous_servers().join("\n"),
            rendezvous_servers_feedback: String::new(),
            rendezvous_servers_error: String::new(),
            matte_theme: settings::load_matte_theme(),
            transparent: true,
            reduced_motion: false,
            logs_text: String::new(),
            logs_loading: false,
            diag_desc: String::new(),
            diag_busy: false,
            diag_result: String::new(),
            diag_confirm_open: false,
            diag_preview: String::new(),
            skill_export_busy: false,
            update_busy: false,
            update_status: String::new(),
            update_release: None,
            prepared_update: None,
            toast: String::new(),
            toast_visible: false,
            toast_serial: 0,
            tx,
        }
    }

    fn selected_device(&self) -> Option<&Device> {
        self.devices
            .iter()
            .find(|d| d.target() == self.selected_id)
            .or_else(|| self.devices.first())
    }

    fn sync_draft_from_selected(&mut self) {
        self.sync_active_stream_displays();
        if let Some(d) = self.selected_device().cloned() {
            self.draft_settings = d
                .stream_settings
                .unwrap_or_else(crate::devices::load_default_stream_settings);
            self.draft_display = d.display_id;
        } else {
            self.draft_settings = crate::devices::load_default_stream_settings();
            self.draft_display = None;
        }
    }

    fn pending_for_current_work(&self, serial: u64, prompt: Prompt, tx: std_mpsc::Sender<Answer>) -> Option<PendingPrompt> {
        let mut pending = PendingPrompt { prompt, reply: Some(tx), password_input: Zeroizing::default() };
        let matches_connecting = self.busy && serial == self.connect_serial;
        let matches_live = self
            .live_streams
            .iter()
            .any(|s| s.serial == serial && s.running.load(Ordering::Acquire));
        if matches_connecting || matches_live {
            return Some(pending);
        }
        pending.prompt.text.zeroize();
        None
    }

    fn disconnect_ssh(&mut self) {
        self.ssh_serial = self.ssh_serial.wrapping_add(1);
        if let Some(cancel) = self.ssh_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.ssh_input_tx = None;
        self.ssh_pending_trust = None;
        self.ssh_connected = false;
        self.ssh_connecting = false;
    }

    fn modal_depth(modal: &ModalKind) -> u8 {
        match modal {
            ModalKind::None => 0,
            ModalKind::Settings
            | ModalKind::Apps
            | ModalKind::Displays
            | ModalKind::Ssh
            | ModalKind::Transfer
            | ModalKind::NewConnection
            | ModalKind::Discovered
            | ModalKind::About
            | ModalKind::HostInviteQr => 1,
            ModalKind::EditDevice
            | ModalKind::UnlockCredential
            | ModalKind::HostPassword
            | ModalKind::RemoveDeviceConfirm
            | ModalKind::AuthPrompt
            | ModalKind::DeviceRoutes
            | ModalKind::HistoryRoutes { .. } => 2,
        }
    }

    fn is_page_modal(modal: &ModalKind) -> bool {
        matches!(
            modal,
            ModalKind::Settings
                | ModalKind::Apps
                | ModalKind::Displays
                | ModalKind::Ssh
                | ModalKind::Transfer
        )
    }

    fn cancel_route_op(&mut self) {
        self.route_op_serial = self.route_op_serial.wrapping_add(1);
        if let Some(cancel) = self.route_op_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.route_op_busy = false;
    }

    fn revert_host_port_controls(&mut self) {
        let port = if self.local_host.host_port == 0 {
            crate::devices::DEFAULT_PORT
        } else {
            self.local_host.host_port
        };
        self.host_port_custom_enabled = port != crate::devices::DEFAULT_PORT;
        self.host_port_input = port.to_string();
        self.host_port_dirty = false;
        self.host_port_toggle_rev = self.host_port_toggle_rev.saturating_add(1);
    }

    fn navigate_to_modal(&mut self, next: ModalKind) {
        self.settings_menu_open = false;
        if self.modal == next {
            return;
        }
        if self.modal == ModalKind::DeviceRoutes {
            self.cancel_route_op();
        }
        let cur_depth = Self::modal_depth(&self.modal);
        let next_depth = Self::modal_depth(&next);
        self.nav_dir = if next == ModalKind::None || next_depth < cur_depth {
            NavDirection::Back
        } else {
            NavDirection::Forward
        };
        self.modal = next;
        self.view_transition_gen = self.view_transition_gen.wrapping_add(1);
    }

    fn navigate_back_home(&mut self) {
        self.navigate_to_modal(ModalKind::None);
    }

    fn apply_apps_reply(
        &mut self,
        request_target: Option<String>,
        host_id: String,
        items: Vec<Application>,
    ) -> bool {
        let resolved_target = request_target
            .or_else(|| self.apps_request_target.take())
            .or_else(|| self.selected_device().map(|d| d.target().to_owned()));
        let Some(origin_target) = resolved_target else {
            return false;
        };
        if self.selected_id != origin_target {
            return false;
        }
        self.apps_target = Some(origin_target);
        self.app_host_id = Some(host_id);
        self.apps = items;
        self.navigate_to_modal(ModalKind::Apps);
        true
    }

    fn apps_modal_device(&self) -> Option<&Device> {
        if let Some(target) = self.apps_target.as_deref() {
            self.devices.iter().find(|d| d.target() == target)
        } else {
            self.selected_device()
        }
    }

    fn apps_modal_target(&self) -> String {
        self.apps_target
            .clone()
            .or_else(|| self.selected_device().map(|d| d.target().to_owned()))
            .unwrap_or_default()
    }

    fn set_settings_scope(&mut self, scope: SettingsScope) {
        if self.settings_scope != scope {
            self.nav_dir = match scope {
                SettingsScope::Host => NavDirection::Forward,
                SettingsScope::Client => NavDirection::Back,
            };
            self.settings_scope = scope;
            self.tab_transition_gen = self.tab_transition_gen.wrapping_add(1);
        }
    }

    fn set_settings_tab(&mut self, tab: SettingsTab) {
        if self.settings_tab != tab {
            self.settings_tab = tab;
            self.tab_transition_gen = self.tab_transition_gen.wrapping_add(1);
        }
    }

    fn set_host_tab(&mut self, tab: HostSettingsTab) {
        if self.host_tab != tab {
            self.host_tab = tab;
            self.tab_transition_gen = self.tab_transition_gen.wrapping_add(1);
        }
    }

    fn set_new_conn_tab(&mut self, tab: NewConnTab) {
        if self.new_conn_tab != tab {
            self.new_conn_tab = tab;
            self.tab_transition_gen = self.tab_transition_gen.wrapping_add(1);
        }
    }

    fn set_app_filter(&mut self, filter: AppFilter) {
        if self.app_filter != filter {
            self.app_filter = filter;
            self.tab_transition_gen = self.tab_transition_gen.wrapping_add(1);
        }
    }

    fn root_classes(&self) -> String {
        let mut classes = Vec::with_capacity(3);
        if self.reduced_motion {
            classes.push("p-reduced-motion");
            classes.push("pl-reduced-motion");
        }
        if !self.transparent {
            classes.push("p-solid");
        }
        classes.join(" ")
    }

    fn home_page_class(&self) -> &'static str {
        if self.modal == ModalKind::None
            && self.view_transition_gen > 0
            && self.nav_dir == NavDirection::Back
        {
            NavDirection::Back.page_class()
        } else {
            ""
        }
    }

    fn active_modal_motion_class(&self) -> &'static str {
        if self.modal == ModalKind::None {
            ""
        } else if Self::is_page_modal(&self.modal) {
            self.nav_dir.page_class()
        } else {
            MotionPreset::Modal.class_name()
        }
    }

    fn open_ssh_device(&mut self, target: &str) -> bool {
        self.navigate_to_modal(ModalKind::Ssh);
        if self.ssh_device == target {
            return false;
        }
        self.disconnect_ssh();
        self.ssh_device = target.to_owned();
        self.ssh_lines.clear();
        self.ssh_status.clear();
        self.ssh_cmd.clear();
        true
    }

    fn stop_receiver(&mut self) {
        if let Some(request) = self.receiver_request.take() {
            request.store(true, Ordering::Release);
        }
        self.receiver = None;
        self.receiver_port = None;
        self.receiver_device.clear();
    }

    fn begin_receiver(&mut self, device_name: &str) -> Arc<AtomicBool> {
        self.stop_receiver();
        let request = Arc::new(AtomicBool::new(false));
        self.receiver_request = Some(Arc::clone(&request));
        self.receiver_device = device_name.to_owned();
        request
    }

    fn is_current_receiver(&self, request: &Arc<AtomicBool>) -> bool {
        self.receiver_request.as_ref().is_some_and(|current| Arc::ptr_eq(current, request))
    }

    fn live_stream_for_target(&self, target: &str) -> Option<&ConcurrentStream> {
        self.live_streams
            .iter()
            .rev()
            .find(|s| s.dest.target == target && s.running.load(Ordering::Acquire))
    }

    fn is_target_streaming(&self, target: &str) -> bool {
        self.live_stream_for_target(target).is_some()
            || (self
                .active_stream_dest
                .as_ref()
                .is_some_and(|dest| dest.target == target)
                && self.active_reconfigure.is_some())
    }

    fn is_streaming_selected_device(&self) -> bool {
        let Some(selected) = self.selected_device().map(|d| d.target()) else {
            return false;
        };
        self.is_target_streaming(selected)
    }

    fn is_active_stream_ready(&self) -> bool {
        if let Some(selected) = self.selected_device().map(|d| d.target()) {
            if let Some(entry) = self.live_stream_for_target(selected) {
                return entry.reconfigure.is_ready();
            }
        }
        self.active_reconfigure
            .as_ref()
            .is_some_and(|ctrl| ctrl.is_ready())
    }

    fn can_reconfigure_active_stream(&self) -> bool {
        let Some(selected) = self.selected_device().map(|d| d.target()) else {
            return false;
        };
        if self.pending_reconfigure.is_some() {
            return false;
        }
        if let Some(entry) = self.live_stream_for_target(selected) {
            return !entry.cancel.load(Ordering::Acquire) && entry.reconfigure.is_ready();
        }
        self.is_streaming_selected_device()
            && !self
                .active_cancel
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
            && self.is_active_stream_ready()
    }

    fn sync_active_stream_displays(&mut self) -> bool {
        let mut synced = false;
        let selected_target = self.selected_device().map(|d| d.target().to_owned());
        let live_updates: Vec<(String, Vec<Display>)> = self
            .live_streams
            .iter()
            .filter_map(|entry| {
                entry
                    .reconfigure
                    .take_displays()
                    .map(|displays| (entry.dest.target.clone(), displays))
            })
            .collect();
        for (target, displays) in live_updates {
            let selected_matches = selected_target.as_deref() == Some(target.as_str());
            self.host_displays.insert(target, displays.clone());
            if selected_matches {
                self.displays = displays;
            }
            synced = true;
        }
        if let Some(displays) = self
            .active_reconfigure
            .as_ref()
            .and_then(|ctrl| ctrl.take_displays())
        {
            if let Some(target) = self
                .active_stream_dest
                .as_ref()
                .map(|dest| dest.target.clone())
            {
                let selected_matches = selected_target.as_deref() == Some(target.as_str());
                self.host_displays.insert(target, displays.clone());
                if selected_matches {
                    self.displays = displays;
                }
            } else {
                self.displays = displays;
            }
            synced = true;
        }
        synced
    }

    fn displays_for_selected(&self) -> &[Display] {
        if let Some(target) = self.selected_device().map(|d| d.target()) {
            if let Some(list) = self.host_displays.get(target) {
                return list.as_slice();
            }
        }
        if self.host_displays.is_empty() {
            self.displays.as_slice()
        } else {
            &[]
        }
    }

    fn begin_reconfigure_save(
        &mut self,
    ) -> Option<(String, StreamSettings, Option<String>, Arc<AtomicBool>)> {
        if !self.can_reconfigure_active_stream() {
            return None;
        }
        let selected = self.selected_device().map(|d| d.target().to_owned());
        let (target, stream) = if let Some(entry) = selected
            .as_deref()
            .and_then(|t| self.live_stream_for_target(t))
        {
            (entry.dest.target.clone(), entry.reconfigure.clone())
        } else {
            (
                self.active_stream_dest.as_ref()?.target.clone(),
                self.active_reconfigure.as_ref()?.clone(),
            )
        };
        let settings = self.draft_settings.clone();
        let display = self.draft_display.clone();
        let privacy = self.privacy_target.as_deref() == Some(target.as_str());
        let cancel = Arc::new(AtomicBool::new(false));
        self.pending_reconfigure = Some(PendingReconfigure::Saving {
            target: target.clone(),
            stream,
            cancel: cancel.clone(),
            privacy,
        });
        Some((target, settings, display, cancel))
    }

    fn finish_reconfigure_save(&mut self, result: Result<Reply, String>) -> String {
        let Some(PendingReconfigure::Saving {
            target,
            stream,
            cancel,
            privacy,
        }) = self
            .pending_reconfigure
            .take_if(|phase| matches!(phase, PendingReconfigure::Saving { .. }))
        else {
            return String::new();
        };
        match result {
            Ok(Reply::Configured(device)) if device.target() == target => {
                let settings = device.stream_settings.clone();
                let display = device.display_id.clone();
                if let Some(entry) = self.devices.iter_mut().find(|d| d.id == device.id) {
                    *entry = device;
                }
                self.sync_draft_from_selected();
                let live_entry = self.live_stream_for_target(&target);
                let stream_matches = self
                    .selected_device()
                    .is_some_and(|d| d.target() == target)
                    && (live_entry.is_some_and(|e| Arc::ptr_eq(&e.reconfigure, &stream))
                        || (self
                            .active_stream_dest
                            .as_ref()
                            .is_some_and(|dest| dest.target == target)
                            && self
                                .active_reconfigure
                                .as_ref()
                                .is_some_and(|active| Arc::ptr_eq(active, &stream))));
                let not_cancelled = !cancel.load(Ordering::Acquire)
                    && !live_entry.is_some_and(|e| e.cancel.load(Ordering::Acquire))
                    && !self
                        .active_cancel
                        .as_ref()
                        .is_some_and(|flag| flag.load(Ordering::Acquire));
                if let Some(settings) =
                    settings.filter(|_| not_cancelled && stream_matches && stream.request_stop())
                {
                    self.pending_reconfigure = Some(PendingReconfigure::Stopping {
                        target,
                        settings,
                        display,
                        privacy,
                    });
                    self.connection_text = "已保存设置，正在关闭当前串流并等待主机恢复…".to_string();
                    "已保存设置，正在关闭当前串流并等待主机恢复…".to_string()
                } else {
                    "已保存设置，下次手动连接时生效。".to_string()
                }
            }
            Ok(Reply::Cancelled) => "已取消应用设置。".to_string(),
            Err(error) => error,
            _ => "未收到该设备的设置保存确认。".to_string(),
        }
    }

    fn take_pending_reconfigure_restart(
        &mut self,
        dest: Option<ActiveStreamTarget>,
        peer: &RecoveryPeer,
        cancelled: bool,
    ) -> Option<(ActiveStreamTarget, StreamSettings, Option<String>)> {
        let PendingReconfigure::Stopping {
            target,
            settings,
            display,
            privacy,
        } = self
            .pending_reconfigure
            .take_if(|phase| matches!(phase, PendingReconfigure::Stopping { .. }))?
        else {
            return None;
        };
        if cancelled {
            return None;
        }
        let mut dest = dest?;
        if dest.target != target
            || !self
                .selected_device()
                .is_some_and(|d| d.target() == dest.target)
        {
            return None;
        }
        dest.privacy = privacy;
        dest.app.id = peer.app_id().or(dest.app.id);
        Some((dest, settings, display))
    }

    fn cancel_active_work(&mut self) {
        self.cancel_route_op();
        self.connect_serial = self.connect_serial.wrapping_add(1);
        if let Some(cancel) = self.active_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        match self.pending_reconfigure.take() {
            Some(PendingReconfigure::Saving { cancel, .. }) => {
                cancel.store(true, Ordering::Release);
            }
            Some(PendingReconfigure::Stopping { .. }) | None => {}
        }
        self.active_reconfigure = None;
        self.active_stream_dest = None;
        self.pending_prompt = None;
        self.connecting = false;
        self.busy = false;
        self.progress = 0.0;
        self.connection_text.clear();
        self.apps_loading = false;
        self.displays_loading = false;
        self.displays_request_target = None;
    }
}

struct InstanceMutex(windows_sys::Win32::Foundation::HANDLE);

impl Drop for InstanceMutex {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CloseHandle(self.0) };
        }
    }
}

unsafe extern "system" fn activation_proc(
    hwnd: HWND, message: u32, wparam: usize, lparam: isize, id: usize, data: usize,
) -> isize {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
        use windows_sys::Win32::UI::WindowsAndMessaging::WM_NCDESTROY;
        let sender = data as *mut tokio_mpsc::UnboundedSender<UiEvent>;
        if message == crate::window::ACTIVATE {
            if wparam == 1 { let _ = (*sender).send(UiEvent::OpenHostAccess); }
            return 0;
        }
        if message == WM_NCDESTROY {
            windows_sys::Win32::UI::WindowsAndMessaging::RemovePropW(hwnd, WINDOW_MARKER);
            RemoveWindowSubclass(hwnd, Some(activation_proc), id);
            drop(Box::from_raw(sender));
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }))
    .unwrap_or_else(|_| windows_sys::Win32::UI::Shell::DefSubclassProc(hwnd, message, wparam, lparam))
}

const WINDOW_MARKER: windows_sys::core::PCWSTR = windows_sys::w!("PiuLink.NativeController.Window");

unsafe extern "system" fn find_controller(hwnd: HWND, result: isize) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if !windows_sys::Win32::UI::WindowsAndMessaging::GetPropW(hwnd, WINDOW_MARKER).is_null() {
            *(result as *mut HWND) = hwnd;
            return 0;
        }
        1
    }))
    .unwrap_or(1)
}

fn install_activation_handler(hwnd: HWND, tx: tokio_mpsc::UnboundedSender<UiEvent>) {
    let sender = Box::into_raw(Box::new(tx));
    unsafe {
        if windows_sys::Win32::UI::Shell::SetWindowSubclass(hwnd, Some(activation_proc), 1, sender as usize) == 0 {
            drop(Box::from_raw(sender));
        } else {
            windows_sys::Win32::UI::WindowsAndMessaging::SetPropW(hwnd, WINDOW_MARKER, 1usize as _);
        }
    }
}

#[cfg(test)]
mod activation_tests {
    use super::*;

    #[test]
    fn opening_another_ssh_device_retires_the_prior_terminal() {
        let (event_tx, _) = tokio_mpsc::unbounded_channel();
        let mut state = MatteUiState::new(PathBuf::new(), event_tx, false);
        assert!(state.open_ssh_device("device-A"));
        let (stdin, mut input) = tokio_mpsc::unbounded_channel();
        let cancel = Arc::new(AtomicBool::new(false));
        state.ssh_cancel = Some(cancel.clone());
        state.ssh_input_tx = Some(SshInputChannel(stdin));
        state.ssh_connected = true;
        state.ssh_lines.push("A terminal".into());
        let first = state.ssh_serial;
        assert!(!state.open_ssh_device("device-A"));
        assert!(state.ssh_connected);
        assert!(state.open_ssh_device("device-B"));
        assert_ne!(state.ssh_serial, first);
        assert!(cancel.load(Ordering::Acquire));
        assert!(!state.ssh_connected);
        assert_eq!(input.blocking_recv(), None);
        assert!(state.ssh_lines.is_empty());
        assert_eq!(derive_device_name("", "[2001:db8::1]:47989"), "2001:db8::1");
    }

    #[test]
    fn receiver_switch_and_stop_invalidate_queued_callbacks() {
        let (ui, _) = tokio_mpsc::unbounded_channel();
        let mut state = MatteUiState::new(PathBuf::new(), ui, false);
        let first = state.begin_receiver("A");
        let second = state.begin_receiver("B");
        assert!(first.load(Ordering::Acquire));
        assert!(!state.is_current_receiver(&first));
        assert!(state.is_current_receiver(&second));
        assert_eq!(state.receiver_device, "B");
        state.stop_receiver();
        assert!(second.load(Ordering::Acquire));
        assert!(!state.is_current_receiver(&second));
        assert!(state.receiver_port.is_none());
    }

    #[test]
    fn cancelled_operation_cannot_display_a_prompt_in_the_next_connection() {
        let (ui, _) = tokio_mpsc::unbounded_channel();
        let mut state = MatteUiState::new(PathBuf::new(), ui, false);
        state.busy = true;
        let old = state.connect_serial;
        state.cancel_active_work();
        state.busy = true;
        let prompt = || Prompt { id: 1, kind: "authorize".into(), host: "fixture".into(), fingerprint: String::new(),
            status: String::new(), sequence: None, text: None };
        let (tx, rx) = std_mpsc::channel();
        assert!(state.pending_for_current_work(old, prompt(), tx).is_none());
        assert_eq!(rx.recv().unwrap().decision, "cancel");
        let (tx, rx) = std_mpsc::channel();
        let current = state.pending_for_current_work(state.connect_serial, prompt(), tx);
        assert!(current.is_some());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn running_controller_receives_local_access_navigation() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, SendMessageW};
        unsafe {
            let hwnd = CreateWindowExW(0, wide("STATIC").as_ptr(), null(), 0, 0, 0, 1, 1,
                std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), null());
            assert!(!hwnd.is_null());
            let (tx, mut rx) = tokio_mpsc::unbounded_channel();
            install_activation_handler(hwnd, tx);
            let mut found: HWND = std::ptr::null_mut();
            assert_eq!(find_controller(hwnd, (&mut found as *mut HWND) as isize), 0);
            assert_eq!(found, hwnd);
            SendMessageW(hwnd, crate::window::ACTIVATE, 1, 0);
            assert!(matches!(rx.try_recv(), Ok(UiEvent::OpenHostAccess)));
            DestroyWindow(hwnd);
            assert!(rx.is_closed());
        }
    }
}

pub fn run_matte_window() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mutex_name = wide("Local\\ATIPiuLabs.PiuLink.NativeController");
    let mutex = unsafe { CreateMutexW(null(), 0, mutex_name.as_ptr()) };
    if !mutex.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe { CloseHandle(mutex) };
        let classic_name = wide("PiuLinkRustClient");
        let open_host = std::env::args_os().any(|arg| arg == "--local-access" || arg == "--host");
        for _ in 0..60 {
            let mut existing = unsafe { FindWindowW(classic_name.as_ptr(), null()) };
            if existing.is_null() {
                unsafe { windows_sys::Win32::UI::WindowsAndMessaging::EnumWindows(Some(find_controller), (&mut existing as *mut HWND) as isize) };
            }
            if !existing.is_null() {
                unsafe {
                    ShowWindow(existing, SW_SHOW);
                    if IsIconic(existing) != 0 {
                        ShowWindow(existing, SW_RESTORE);
                    }
                    SetForegroundWindow(existing);
                    if open_host {
                        windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(existing, crate::window::ACTIVATE, 1, 0);
                    }
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        return;
    }
    let _mutex = InstanceMutex(mutex);
    let silent = std::env::args_os().any(|arg| arg == "--silent");
    if !crate::webview2_runtime::ensure_ready(silent) {
        return;
    }
    crate::tray::start();
    std::thread::spawn(|| settings::record_event("app.start"));

    let icon = load_window_icon();
    let initial_theme = match settings::load_matte_theme() {
        settings::MatteTheme::Light => Theme::Light,
        settings::MatteTheme::Dark => Theme::Dark,
        settings::MatteTheme::System => {
            if settings::system_prefers_dark() {
                Theme::Dark
            } else {
                Theme::Light
            }
        }
    };
    let mut wb = WindowBuilder::new()
        .with_title("PiuLink")
        .with_decorations(false)
        .with_visible(!silent)
        .with_inner_size(LogicalSize::new(1120.0, 700.0))
        .with_min_inner_size(LogicalSize::new(880.0, 600.0))
        .with_theme(Some(initial_theme))
        .with_resizable(true);
    if let Some(icon) = icon {
        wb = wb.with_window_icon(Some(icon));
    }

    let data_dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("ATIPiu Labs")
        .join("PiuLink")
        .join("WebView2");
    let _ = std::fs::create_dir_all(&data_dir);

    let mut cfg = Config::new()
        .with_data_directory(data_dir)
        .with_menu(None)
        .with_window(wb);
    if std::env::var_os("PIULINK_MATTE_SMOKE").is_none() {
        cfg = cfg.with_close_behaviour(WindowCloseBehaviour::LastWindowHides);
    }

    dioxus::LaunchBuilder::desktop()
        .with_cfg(cfg)
        .launch(App);
    crate::tray::stop();
}

fn load_window_icon() -> Option<TaoIcon> {
    let exe_ico = std::env::current_exe()
        .ok()
        .and_then(|p| std::fs::read(p.with_file_name("PiuLink.ico")).ok());
    let ico_bytes = exe_ico.as_deref().unwrap_or(EMBEDDED_ICO);
    let png_slice = extract_best_png_from_ico(ico_bytes)?;
    let (w, h, rgba) = decode_png_rgba(png_slice)?;
    TaoIcon::from_rgba(rgba, w, h).ok()
}

fn extract_best_png_from_ico(ico: &[u8]) -> Option<&[u8]> {
    if ico.len() < 6 {
        return None;
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if ico.len() < 6 + count * 16 {
        return None;
    }
    let mut best: Option<(u32, &[u8])> = None;
    for i in 0..count {
        let entry = &ico[6 + i * 16..6 + (i + 1) * 16];
        let w = if entry[0] == 0 { 256 } else { u32::from(entry[0]) };
        let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        if offset.checked_add(size).is_some_and(|end| end <= ico.len()) {
            let chunk = &ico[offset..offset + size];
            if chunk.starts_with(b"\x89PNG\r\n\x1a\n") {
                let score = if w == 64 { 1000 } else if w == 48 { 900 } else { w };
                if best.is_none_or(|(best_score, _)| score > best_score) {
                    best = Some((score, chunk));
                }
            }
        }
    }
    best.map(|(_, chunk)| chunk)
}

fn decode_png_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    struct ComInit;
    impl Drop for ComInit {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return None;
        }
        let _com = ComInit;
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = factory
            .CreateDecoder(&GUID_ContainerFormatPng, &GUID_VendorMicrosoft)
            .ok()?;
        decoder
            .Initialize(&stream, WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height).ok()?;
        if width == 0 || height == 0 || width > 512 || height > 512 {
            return None;
        }
        let stride = width.checked_mul(4)?;
        let total = (stride as usize).checked_mul(height as usize)?;
        let mut rgba = vec![0u8; total];
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        converter.CopyPixels(null(), stride, &mut rgba).ok()?;
        Some((width, height, rgba))
    }
}

fn current_hwnd() -> HWND {
    window().window.hwnd() as HWND
}

struct UrlShellSta(bool);

impl Drop for UrlShellSta {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn spawn_open_url(url: String) {
    std::thread::spawn(move || {
        let _sta = UrlShellSta(unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok()
        });
        let open_w = wide("open");
        let url_w = wide(&url);
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                open_w.as_ptr(),
                url_w.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            );
        }
    });
}

fn open_external_url(url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    spawn_open_url(url.to_owned());
}

fn host_executable(exe_path: &Path) -> Option<PathBuf> {
    Some(
        exe_path
            .parent()?
            .parent()?
            .join("PiuLink Host")
            .join("PiuLink.Host.exe"),
    )
}

fn qr_svg_markup_sized(text: &str, px: u32) -> Option<String> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let w = code.width();
    let total = w + 8;
    let mut rects = String::new();
    for y in 0..w {
        for x in 0..w {
            if code[(x, y)] == qrcode::Color::Dark {
                rects.push_str(&format!(
                    r#"<rect x="{}" y="{}" width="1" height="1"/>"#,
                    x + 4,
                    y + 4
                ));
            }
        }
    }
    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total} {total}" width="{px}" height="{px}" shape-rendering="crispEdges"><rect width="{total}" height="{total}" fill="#ffffff"/><g fill="#24323a">{rects}</g></svg>"##
    ))
}

fn clear_host_passwords(s: &mut MatteUiState) {
    s.host_new_pwd_input.zeroize();
    s.host_pwd_confirm_disconnect = false;
    s.host_action_pwd_input.zeroize();
    s.trust_pwd_target_fp = None;
    s.edit_unlock_input.zeroize();
    if let Some(p) = s.pending_prompt.as_mut() {
        p.password_input.zeroize();
    }
}

fn effective_host_action_password(s: &MatteUiState) -> Zeroizing<String> {
    Zeroizing::new(s.host_action_pwd_input.clone())
}

fn open_diagnostics_upload(mut state: Signal<MatteUiState>, prefill_error: String) {
    let (desc, exe, tx) = {
        let mut st = state.write();
        st.set_settings_scope(SettingsScope::Client);
        st.set_settings_tab(SettingsTab::Diagnostics);
        st.diag_confirm_open = false;
        st.diag_result.clear();
        if st.diag_desc.trim().is_empty() && !prefill_error.trim().is_empty() {
            st.diag_desc = prefill_error.chars().take(180).collect();
        }
        st.navigate_to_modal(ModalKind::Settings);
        if st.diag_busy {
            return;
        }
        st.diag_busy = true;
        (st.diag_desc.clone(), st.exe_path.clone(), st.tx.clone())
    };
    std::thread::spawn(move || {
        let res = settings::preview_diagnostics_json(&exe, &desc);
        let _ = tx.send(UiEvent::DiagnosticsPreviewReady(desc, res));
    });
}

fn announce(mut state: Signal<MatteUiState>, msg: impl Into<String>) {
    let msg = msg.into();
    let serial = {
        let mut s = state.write();
        s.toast_serial += 1;
        s.toast = msg;
        s.toast_visible = true;
        s.toast_serial
    };
    spawn(async move {
        tokio::time::sleep(Duration::from_millis(3200)).await;
        let mut s = state.write();
        if s.toast_serial == serial {
            s.toast_visible = false;
            s.toast.clear();
        }
    });
}

fn copy_text(text: &str) -> bool {
    let hwnd = current_hwnd();
    unsafe {
        let seq = GetClipboardSequenceNumber();
        crate::clipboard::exchange(hwnd, Some(seq), Some(text)).is_some_and(|s| s.applied)
    }
}

fn read_clipboard_text() -> Option<String> {
    let hwnd = current_hwnd();
    unsafe { crate::clipboard::read_text(hwnd) }
}

fn trigger_export_skill(mut state: Signal<MatteUiState>) {
    let tx = {
        let mut st = state.write();
        if st.skill_export_busy {
            return;
        }
        st.skill_export_busy = true;
        st.tx.clone()
    };
    std::thread::spawn(move || {
        let outcome = match unsafe { settings::pick_skill_save_path(std::ptr::null_mut()) } {
            Ok(Some(path)) => settings::export_skill_zip(&path).map(|()| {
                Some(
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("piulink-diagnose-skill.zip")
                        .to_string(),
                )
            }),
            Ok(None) => Ok(None),
            Err(err) => Err(err),
        };
        let _ = tx.send(UiEvent::SkillExported(outcome));
    });
}

fn spawn_load_devices(state: Signal<MatteUiState>) {
    let tx = state.read().tx.clone();
    std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        let res = Backend::call(Action::LoadDevices, &cancel, |_, _| {}).map(|reply| match reply {
            Reply::Devices(devices) => devices,
            _ => Vec::new(),
        });
        let _ = tx.send(UiEvent::DevicesLoaded(res));
    });
}

fn spawn_background_receiver(mut state: Signal<MatteUiState>, target: String, device_name: String) {
    let tx = state.read().tx.clone();
    let cancel = state.write().begin_receiver(&device_name);
    std::thread::spawn(move || {
        let result = (|| -> Result<ActiveFileReceiver, String> {
            let inbox = files::inbox()?;
            let resolved = crate::devices::routes::resolve_for_stream(&target, &cancel)?;
            let route = resolved.tunnel;
            let tunnel = route.as_ref().and_then(crate::invite::Route::file_route);
            let session = match resolved.paired_peer {
                Some(host) => FileSession::from_paired(host, tunnel)?,
                None => FileSession::open(&resolved.address, tunnel, &cancel)?,
            };
            let saved_tx = tx.clone();
            let saved_request = Arc::clone(&cancel);
            let listener = session.start_receiver(&inbox, &cancel, move |path| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let kind = if path.is_dir() { "文件夹" } else { "文件" };
                let _ = saved_tx.send(UiEvent::FileStatus(Arc::clone(&saved_request), format!("已接收{kind}: {name}")));
            })?;
            Ok(ActiveFileReceiver {
                listener,
                _route: route,
            })
        })();
        if cancel.load(Ordering::Acquire) {
            return;
        }
        match result {
            Ok(receiver) => {
                let _ = tx.send(UiEvent::ReceiverStarted {
                    request: cancel,
                    device_name,
                    receiver,
                });
            }
            Err(err) => {
                let _ = tx.send(UiEvent::ReceiverError(cancel, err));
            }
        }
    });
}

fn available_video_codecs(codec_modes: Option<u32>) -> Vec<&'static str> {
    let mut codecs = vec!["auto", "H.264"];
    if codec_modes.is_none_or(|modes| modes & 0x0100 != 0) {
        codecs.push("HEVC");
    }
    if codec_modes.is_none_or(|modes| modes & 0x010000 != 0) {
        codecs.push("AV1");
    }
    codecs
}

fn spawn_probe_host_codecs(state: Signal<MatteUiState>) {
    let (device_key, address, tx) = {
        let st = state.read();
        let Some(dev) = st.selected_device() else {
            return;
        };
        (
            dev.target().to_string(),
            dev.address.clone(),
            st.tx.clone(),
        )
    };
    if address.trim().is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        let route = crate::devices::routes::resolve_for_stream(&device_key, &cancel).ok();
        let mut probed_displays: Option<Vec<Display>> = None;
        let gamepad_modes = route.as_ref().and_then(|route| {
            let discovered;
            let peer = if let Some(peer) = &route.paired_peer { peer } else {
                discovered = crate::native_session::PairedHost::discover_expected_cancellable(
                    &route.address, route.expected_host, Some(&cancel), "主机身份已变化。",
                ).ok()?;
                &discovered
            };
            let forwarded = route
                .tunnel
                .as_ref()
                .and_then(crate::invite::Route::forwarded_companion_port);
            if let Ok(list) = crate::native_session::displays_from_peer(peer, forwarded, Some(&cancel)) {
                probed_displays = Some(list.into_iter().map(Display::from).collect());
            }
            crate::stream::launch::gamepad_modes(peer, &cancel).ok()
        }).unwrap_or_default();
        let codec_modes = route.and_then(|route| {
                route
                    .paired_peer
                    .as_ref()
                    .and_then(|peer| peer.advertisement().server_codec_modes)
                    .or_else(|| {
                        crate::native_session::stream_advertisement_cancellable(
                            &route.address,
                            Some(&cancel),
                        )
                        .ok()
                        .and_then(|adv| adv.server_codec_modes)
                    })
            })
            .or_else(|| {
                crate::native_session::stream_advertisement_cancellable(&address, Some(&cancel))
                    .ok()
                    .and_then(|adv| adv.server_codec_modes)
            });
        let _ = tx.send(UiEvent::HostCodecModesLoaded {
            device_key,
            codec_modes,
            gamepad_modes,
            displays: probed_displays,
        });
    });
}

fn persist_draft_settings(mut state: Signal<MatteUiState>) {
    let (dev_id, stgs, disp) = {
        let mut st = state.write();
        let stgs = st.draft_settings.clone();
        let disp = st.draft_display.clone();
        let id = st.selected_device().and_then(|d| d.id.clone());
        if let Some(ref id) = id {
            if let Some(entry) = st.devices.iter_mut().find(|d| d.id.as_deref() == Some(id.as_str())) {
                entry.stream_settings = Some(stgs.clone());
                entry.display_id = disp.clone();
            }
        }
        (id, stgs, disp)
    };
    let mut defaults = stgs.clone();
    defaults.extras.host_gamepad.clear();
    defaults.extras.microphone_backend.clear();
    let _ = crate::devices::save_default_stream_settings(&defaults);
    let Some(dev_id) = dev_id else {
        return;
    };
    let tx = state.read().tx.clone();
    std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        if let Ok(Reply::Configured(device)) =
            Backend::call(Action::Configure(dev_id, stgs, disp), &cancel, |_, _| {})
        {
            let _ = tx.send(UiEvent::Activity(device));
        }
    });
}

fn apply_active_stream_reconfigure(mut state: Signal<MatteUiState>) {
    let Some((target, settings, display, cancel)) = state.write().begin_reconfigure_save() else {
        return;
    };
    let mut defaults = settings.clone();
    defaults.extras.host_gamepad.clear();
    defaults.extras.microphone_backend.clear();
    let _ = crate::devices::save_default_stream_settings(&defaults);
    announce(state, "正在保存连接设置…");
    let tx = state.read().tx.clone();
    std::thread::spawn(move || {
        let result = crate::devices::handle(Action::Configure(target, settings, display), &cancel);
        let _ = tx.send(UiEvent::ReconfigureSaved(result));
    });
}

fn start_stream(
    state: Signal<MatteUiState>,
    target: String,
    app: String,
    app_id: Option<u32>,
    route_id: Option<Uuid>,
) {
    start_stream_inner(state, target, app, app_id, route_id, None, None, None, None);
}

#[allow(clippy::too_many_arguments)]
fn start_stream_inner(
    mut state: Signal<MatteUiState>,
    target: String,
    app: String,
    app_id: Option<u32>,
    route_id: Option<Uuid>,
    privacy_override: Option<bool>,
    settings_override: Option<StreamSettings>,
    display_override: Option<Option<String>>,
    reconfigure_from: Option<RecoveryPeer>,
) {
    let mut s = state.write();
    s.live_streams.retain(|entry| entry.running.load(Ordering::Acquire));
    if s.busy {
        return;
    }
    if s.live_stream_for_target(&target).is_some() {
        s.error = "该主机已在串流窗口中运行；可切换到其他主机继续多开窗口。".to_string();
        return;
    }
    let dev = s.devices.iter().find(|d| d.target() == target).cloned();
    let settings = settings_override.unwrap_or_else(|| {
        dev.as_ref()
            .and_then(|d| d.stream_settings.clone())
            .unwrap_or_else(crate::devices::load_default_stream_settings)
    });
    let display = display_override.unwrap_or_else(|| dev.and_then(|d| d.display_id));
    let privacy = privacy_override
        .unwrap_or_else(|| s.privacy_target.as_deref() == Some(target.as_str()));
    let cancel = Arc::new(AtomicBool::new(false));
    let reconfigure = Arc::new(ReconfigureControl::default());
    let stream_running = Arc::new(AtomicBool::new(true));
    let is_reconfigure = reconfigure_from.is_some();
    let dest = ActiveStreamTarget {
        target: target.clone(),
        app: Application {
            id: app_id,
            name: app.clone(),
        },
        privacy,
        route_id,
    };
    s.active_cancel = Some(cancel.clone());
    s.active_reconfigure = Some(reconfigure.clone());
    s.active_stream = Some(stream_running.clone());
    s.active_stream_dest = Some(dest.clone());
    s.pending_reconfigure = None;
    s.busy = true;
    s.connecting = true;
    s.connect_serial = s.connect_serial.wrapping_add(1);
    let serial = s.connect_serial;
    s.live_streams.push(ConcurrentStream {
        serial,
        dest,
        running: stream_running.clone(),
        cancel: cancel.clone(),
        reconfigure: reconfigure.clone(),
    });
    s.progress = 0.16;
    s.connection_text = if is_reconfigure {
        "正在用新设置重新连接…".to_string()
    } else {
        "正在查找可用连接线路…".to_string()
    };
    s.error.clear();
    s.modal = ModalKind::None;
    s.menu_open = false;

    let tx = s.tx.clone();
    std::thread::spawn(move || {
        struct StreamGuard(Arc<AtomicBool>);
        impl Drop for StreamGuard {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _guard = StreamGuard(stream_running);
        let prompt_tx = tx.clone();
        let status_tx = tx.clone();
        let activity_tx = tx.clone();
        let result = Backend::call_with_status(
            Action::Stream {
                target,
                app,
                app_id,
                route_id,
                display,
                settings,
                privacy,
                reconfigure_from,
                reconfigure,
            },
            &cancel,
            move |prompt, answer| {
                let _ = prompt_tx.send(UiEvent::Prompt(serial, prompt, answer));
            },
            move |msg| {
                let _ = status_tx.send(UiEvent::Status(serial, msg));
            },
            move |device| {
                let _ = activity_tx.send(UiEvent::Activity(device));
            },
        );
        settings::record_event(if result.is_err() { "app.error" } else { "app.event" });
        let _ = tx.send(UiEvent::StreamFinished { serial, result });
    });
}

fn spawn_action(mut state: Signal<MatteUiState>, action: Action, status_msg: &str) {
    let (tx, cancel, serial) = {
        let mut s = state.write();
        if s.busy {
            return;
        }
        let apps_target = match &action {
            Action::Apps(target) => Some(target.clone()),
            _ => None,
        };
        let displays_target = match &action {
            Action::Displays(target) => Some(target.clone()),
            _ => None,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        s.active_cancel = Some(cancel.clone());
        s.busy = true;
        s.apps_loading = apps_target.is_some();
        s.apps_request_target = apps_target;
        s.displays_loading = displays_target.is_some();
        s.displays_request_target = displays_target;
        s.error.clear();
        s.connection_text = status_msg.to_string();
        s.connect_serial = s.connect_serial.wrapping_add(1);
        (s.tx.clone(), cancel, s.connect_serial)
    };
    std::thread::spawn(move || {
        let prompt_tx = tx.clone();
        let res = Backend::call(action, &cancel, move |prompt, answer| {
            let _ = prompt_tx.send(UiEvent::Prompt(serial, prompt, answer));
        });
        let _ = tx.send(UiEvent::ActionFinished(serial, res));
    });
}

fn prompt_status_text(status: &str) -> String {
    if let Some(rest) = status.strip_prefix("PasswordRejected:") {
        if let Ok(n) = rest.trim().parse::<u8>() {
            return format!("密码错误，还可重试 {n} 次");
        }
    }
    match status {
        "PasswordRejected" => "密码错误，请重试。".to_string(),
        "ApprovalTimedOut" => "等待主机确认超时，可输入主机连接密码直接进入。".to_string(),
        "ApprovalInterrupted" => "授权连接已中断，可输入主机连接密码直接进入。".to_string(),
        "Declined" => "主机已拒绝本次连接".to_string(),
        _ => "正在等待主机确认…".to_string(),
    }
}

#[component]
fn App() -> Element {
    let open_host_on_start = use_hook(|| {
        std::env::args_os().any(|arg| arg == "--local-access" || arg == "--host")
    });
    let exe_path = use_hook(|| {
        std::env::current_exe().unwrap_or_else(|_| PathBuf::from("PiuLink.Client.Rust.exe"))
    });
    let (tx_init, rx_init) = use_hook(|| {
        let (tx, rx) = tokio_mpsc::unbounded_channel::<UiEvent>();
        (tx, Arc::new(Mutex::new(Some(rx))))
    });

    let exe_path_hook = exe_path.clone();
    let tx_hook = tx_init.clone();
    let startup_once = use_hook(|| Arc::new(AtomicBool::new(false)));
    let mut state = use_signal(move || MatteUiState::new(exe_path, tx_init, open_host_on_start));

    // Startup: LoadDevices + background FileReceiver + silent Host startup + local host polling + UiEvent loop
    use_effect(move || {
        if startup_once.swap(true, Ordering::SeqCst) {
            return;
        }
        install_activation_handler(current_hwnd(), tx_hook.clone());
        spawn_load_devices(state);
        if open_host_on_start {
            spawn_load_authorized_devices(state);
            spawn_load_host_languages(state);
        }

        let exe = exe_path_hook.clone();
        let tx_poll = tx_hook.clone();
        let gen_atomic = state.read().local_host_gen_atomic.clone();
        if settings::local_host_installed(&exe) {
            if let Some(host_exe) = host_executable(&exe).filter(|p| p.is_file()) {
                let mut cmd = std::process::Command::new(&host_exe);
                if let Some(parent) = host_exe.parent() {
                    cmd.current_dir(parent);
                }
                let _ = cmd.arg("--silent").spawn();
            }
            std::thread::spawn(move || {
                loop {
                    let stop = AtomicBool::new(false);
                    let gen = gen_atomic.load(Ordering::Acquire);
                    let poll = settings::query_local_access_summary(&exe, &stop);
                    if tx_poll.send(UiEvent::LocalHost { gen, poll }).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(3));
                }
            });
        }

        let rx_opt = rx_init.lock().ok().and_then(|mut g| g.take());
        if let Some(mut rx) = rx_opt {
            spawn(async move {
                let mut auto_receiver_attempted = false;
                while let Some(ev) = rx.recv().await {
                    match ev {
                        UiEvent::OpenHostAccess => {
                            let mut s = state.write();
                            // A pending authentication choice must stay visible until the user answers it.
                            if s.pending_prompt.is_none() {
                                s.set_settings_scope(SettingsScope::Host);
                                s.set_host_tab(HostSettingsTab::Security);
                                s.navigate_to_modal(ModalKind::Settings);
                                s.menu_open = false;
                                drop(s);
                                spawn_load_authorized_devices(state);
                                spawn_load_host_languages(state);
                            }
                        }
                        UiEvent::DevicesLoaded(res) => match res {
                            Ok(devices) => {
                                let first_target = devices
                                    .first()
                                    .map(|d| (d.target().to_owned(), d.name.clone()));
                                {
                                    let mut s = state.write();
                                    s.devices = devices;
                                    if s.selected_id.is_empty()
                                        || !s.devices.iter().any(|d| d.target() == s.selected_id)
                                    {
                                        s.selected_id = s
                                            .devices
                                            .first()
                                            .map(|d| d.target().to_owned())
                                            .unwrap_or_default();
                                    }
                                    s.sync_draft_from_selected();
                                }
                                if !auto_receiver_attempted {
                                    auto_receiver_attempted = true;
                                    if let Some((target, name)) = first_target {
                                        spawn_background_receiver(state, target, name);
                                    }
                                }
                            }
                            Err(err) => {
                                state.write().error = err;
                            }
                        },
                        UiEvent::Prompt(serial, prompt, tx) => {
                            let Some(mut pending) = state.read().pending_for_current_work(serial, prompt, tx) else { continue; };
                            if pending.prompt.kind == "clipboard" {
                                let prompt = &mut pending.prompt;
                                let incoming = Zeroizing::new(prompt.text.take());
                                let hwnd = current_hwnd();
                                let mut answer = Answer {
                                    id: prompt.id,
                                    decision: "clipboard",
                                    password: None,
                                    sequence: None,
                                    text: None,
                                    applied: false,
                                };
                                if let Some(snap) = unsafe {
                                    crate::clipboard::exchange(
                                        hwnd,
                                        prompt.sequence,
                                        incoming.as_deref(),
                                    )
                                } {
                                    answer.sequence = Some(snap.sequence);
                                    answer.text = snap.text;
                                    answer.applied = snap.applied;
                                }
                                if let Some(reply) = pending.reply.take() { let _ = reply.send(answer); }
                            } else {
                                let mut s = state.write();
                                s.pending_prompt = Some(pending);
                                s.navigate_to_modal(ModalKind::AuthPrompt);
                            }
                        }
                        UiEvent::Status(serial, msg) => {
                            let mut s = state.write();
                            s.sync_active_stream_displays();
                            if s.connect_serial == serial && s.connecting {
                                let ready_now = s
                                    .live_streams
                                    .iter()
                                    .find(|e| e.serial == serial)
                                    .is_some_and(|e| e.reconfigure.is_ready())
                                    || s.is_active_stream_ready();
                                if ready_now {
                                    // Stream window is now live; unlock the main window so the user
                                    // can immediately connect to additional hosts in parallel windows.
                                    s.busy = false;
                                    s.connecting = false;
                                    s.progress = 0.0;
                                    s.connection_text.clear();
                                    s.active_cancel = None;
                                } else {
                                    s.connection_text = msg.clone();
                                    s.progress = (s.progress + 0.14).min(0.9);
                                    if s.modal == ModalKind::AuthPrompt
                                        && s.pending_prompt
                                            .as_ref()
                                            .is_some_and(|p| p.prompt.kind == "authorize")
                                        && msg != "正在等待主机确认…"
                                    {
                                        s.pending_prompt = None;
                                        s.modal = ModalKind::None;
                                    }
                                }
                            }
                        }
                        UiEvent::Activity(updated) => {
                            let mut s = state.write();
                            s.sync_active_stream_displays();
                            if s.connecting && s.is_active_stream_ready() {
                                s.busy = false;
                                s.connecting = false;
                                s.progress = 0.0;
                                s.connection_text.clear();
                                s.active_cancel = None;
                            }
                            if let Some(id) = updated.id.as_deref() {
                                if let Some(existing) =
                                    s.devices.iter_mut().find(|d| d.id.as_deref() == Some(id))
                                {
                                    existing.last_connected_at = updated.last_connected_at;
                                    existing.recent_applications = updated.recent_applications;
                                    existing.recent_apps = updated.recent_apps;
                                }
                            }
                        }
                        UiEvent::ReconfigureSaved(result) => {
                            let message = state.write().finish_reconfigure_save(result);
                            if !message.is_empty() {
                                announce(state, message);
                            }
                        }
                        UiEvent::StreamFinished { serial, result } => {
                            let (is_current, matched_live) = {
                                let r = state.read();
                                (
                                    r.connect_serial == serial,
                                    r.live_streams.iter().any(|e| e.serial == serial),
                                )
                            };
                            if !is_current && !matched_live {
                                continue;
                            }
                            let mut route_retry: Option<(Uuid, String)> = None;
                            let mut notice: Option<String> = None;
                            let mut restart: Option<(ActiveStreamTarget, StreamSettings, Option<String>, RecoveryPeer)> = None;
                            {
                                let mut s = state.write();
                                let removed = s
                                    .live_streams
                                    .iter()
                                    .position(|e| e.serial == serial)
                                    .map(|idx| s.live_streams.remove(idx));
                                let was_cancelled = removed
                                    .as_ref()
                                    .is_some_and(|e| e.cancel.load(Ordering::Acquire))
                                    || (is_current
                                        && s.active_cancel
                                            .as_ref()
                                            .is_some_and(|flag| flag.load(Ordering::Acquire)));
                                let finished_dest = removed
                                    .as_ref()
                                    .map(|e| e.dest.clone())
                                    .or_else(|| {
                                        if is_current {
                                            s.active_stream_dest.take()
                                        } else {
                                            None
                                        }
                                    });
                                if is_current {
                                    s.active_stream_dest = None;
                                    s.active_cancel = None;
                                    s.active_reconfigure = None;
                                    s.active_stream = None;
                                    s.pending_prompt = None;
                                    if s.modal == ModalKind::AuthPrompt {
                                        s.navigate_back_home();
                                    }
                                    s.busy = false;
                                    s.connecting = false;
                                    s.progress = 0.0;
                                    s.connection_text.clear();
                                }
                                match result {
                                    Ok(Reply::StreamClosed) => {
                                        s.pending_reconfigure = None;
                                        notice = Some("串流会话已结束".to_string());
                                    }
                                    Ok(Reply::StreamReadyToReconfigure(peer)) => {
                                        if let Some((dest, settings, display)) = s
                                            .take_pending_reconfigure_restart(
                                                finished_dest,
                                                &peer,
                                                was_cancelled,
                                            )
                                        {
                                            restart = Some((dest, settings, display, peer));
                                        } else {
                                            notice = Some("串流配置已更新，请重新连接".to_string());
                                        }
                                    }
                                    Ok(Reply::Cancelled) => {
                                        s.pending_reconfigure = None;
                                        notice = Some("已取消连接".to_string());
                                    }
                                    Ok(Reply::StreamRouteUnavailable(reason)) => {
                                        s.pending_reconfigure = None;
                                        let log_detail = reason.clone();
                                        std::thread::spawn(move || {
                                            settings::record_event_detail("connect.stream", log_detail);
                                        });
                                        if let Some(pid) = s
                                            .selected_device()
                                            .and_then(|d| d.id.as_deref())
                                            .and_then(|id| id.parse::<Uuid>().ok())
                                        {
                                            route_retry = Some((pid, reason));
                                        } else {
                                            s.error = reason;
                                        }
                                    }
                                    Ok(Reply::StreamInterrupted(_)) => {
                                        s.pending_reconfigure = None;
                                        std::thread::spawn(move || {
                                            settings::record_event_detail("connect.stream", "stream interrupted");
                                        });
                                        s.error = "远端串流已中断".to_string();
                                    }
                                    Ok(_) => {
                                        s.pending_reconfigure = None;
                                    }
                                    Err(err) => {
                                        s.pending_reconfigure = None;
                                        let log_detail = err.clone();
                                        std::thread::spawn(move || {
                                            settings::record_event_detail("connect.stream", log_detail);
                                        });
                                        s.error = err;
                                    }
                                }
                            }
                            if let Some((dest, settings, display, peer)) = restart {
                                start_stream_inner(
                                    state,
                                    dest.target,
                                    dest.app.name,
                                    dest.app.id,
                                    dest.route_id,
                                    Some(dest.privacy),
                                    Some(settings),
                                    Some(display),
                                    Some(peer),
                                );
                                continue;
                            }
                            if let Some((pid, reason)) = route_retry {
                                if let Ok(entries) = routes::connection_history(Some(pid)) {
                                    let mut s = state.write();
                                    s.history_entries = entries;
                                    s.navigate_to_modal(ModalKind::HistoryRoutes {
                                        profile_filter: Some(pid),
                                        retry_reason: Some(reason),
                                    });
                                } else {
                                    state.write().error = reason;
                                }
                            }
                            if let Some(msg) = notice {
                                announce(state, msg);
                            }
                            spawn_load_devices(state);
                        }
                        UiEvent::ActionFinished(serial, res) => {
                            if state.read().connect_serial != serial { continue; }
                            let mut toast_msg: Option<String> = None;
                            let mut refresh_devices = false;
                            {
                                let mut s = state.write();
                                s.active_cancel = None;
                                s.pending_prompt = None;
                                if s.modal == ModalKind::AuthPrompt {
                                    s.navigate_back_home();
                                }
                                s.busy = false;
                                s.apps_loading = false;
                                let apps_req_target = s.apps_request_target.take();
                                s.displays_loading = false;
                                match res {
                                    Ok(Reply::Devices(devices)) => {
                                        s.devices = devices;
                                        s.sync_draft_from_selected();
                                    }
                                    Ok(Reply::Discovered(found)) => {
                                        s.discovered = found;
                                        s.navigate_to_modal(ModalKind::Discovered);
                                    }
                                    Ok(Reply::Saved(device)) => {
                                        let target = device.target().to_owned();
                                        if let Some(entry) =
                                            s.devices.iter_mut().find(|d| d.id == device.id)
                                        {
                                            *entry = device;
                                        } else {
                                            s.devices.push(device);
                                        }
                                        s.selected_id = target;
                                        s.sync_draft_from_selected();
                                        s.new_invite_input.clear();
                                        s.new_manual_port.clear();
                                        s.new_advanced_open = false;
                                        s.new_name_input.clear();
                                        s.new_addr_input.clear();
                                        s.new_addr_error.clear();
                                        s.edit_error.clear();
                                        clear_host_passwords(&mut s);
                                        s.navigate_back_home();
                                        refresh_devices = true;
                                        toast_msg = Some("设备已保存".to_string());
                                    }
                                    Ok(Reply::Configured(device)) => {
                                        if let Some(entry) =
                                            s.devices.iter_mut().find(|d| d.id == device.id)
                                        {
                                            *entry = device;
                                        }
                                        s.sync_draft_from_selected();
                                        toast_msg = Some("设置已保存".to_string());
                                    }
                                    Ok(Reply::Removed) => {
                                        let sel = s.selected_id.clone();
                                        s.devices.retain(|d| d.target() != sel);
                                        s.selected_id = s
                                            .devices
                                            .first()
                                            .map(|d| d.target().to_owned())
                                            .unwrap_or_default();
                                        s.sync_draft_from_selected();
                                        s.navigate_back_home();
                                        refresh_devices = true;
                                        toast_msg = Some("已移除设备".to_string());
                                    }
                                    Ok(Reply::Apps { host_id, items }) => {
                                        s.apply_apps_reply(apps_req_target, host_id, items);
                                    }
                                    Ok(Reply::AppFavoriteSaved { device, favorite }) => {
                                        if let Some(entry) =
                                            s.devices.iter_mut().find(|d| d.id == device.id)
                                        {
                                            *entry = device;
                                        }
                                        toast_msg = Some(if favorite {
                                            "已收藏应用".to_string()
                                        } else {
                                            "已取消收藏".to_string()
                                        });
                                    }
                                    Ok(Reply::Displays(displays)) => {
                                        let req_target = s
                                            .displays_request_target
                                            .take()
                                            .or_else(|| s.selected_device().map(|d| d.target().to_owned()));
                                        if let Some(target) = req_target {
                                            s.host_displays.insert(target, displays.clone());
                                        }
                                        s.displays = displays;
                                        s.navigate_to_modal(ModalKind::Displays);
                                    }
                                    Ok(Reply::Woken) => {
                                        toast_msg = Some("已发送网络唤醒魔术包".to_string());
                                    }
                                    Ok(Reply::ClosedRemoteApp) => {
                                        toast_msg = Some("已关闭远端当前应用".to_string());
                                    }
                                    Ok(Reply::Cancelled) => {
                                        toast_msg = Some("已取消操作".to_string());
                                    }
                                    Ok(_) => {}
                                    Err(err) => {
                                        match s.modal {
                                            ModalKind::NewConnection => s.new_addr_error = err,
                                            ModalKind::EditDevice | ModalKind::UnlockCredential => {
                                                s.edit_error = err;
                                            }
                                            _ => {
                                                s.error = err.clone();
                                                toast_msg = Some(err);
                                            }
                                        }
                                    }
                                }
                            }
                            if refresh_devices {
                                spawn_load_devices(state);
                            }
                            if let Some(msg) = toast_msg {
                                announce(state, msg);
                            }
                        }
                        UiEvent::RouteOpFinished { serial, result } => {
                            if state.read().route_op_serial != serial {
                                continue;
                            }
                            let mut reload_devices = false;
                            let message = {
                                let mut s = state.write();
                                s.route_op_busy = false;
                                s.route_op_cancel = None;
                                match result {
                                    Ok(RouteOpResult::Activated { routes, fixed }) => {
                                        s.device_routes = routes;
                                        s.device_routes_fixed = fixed;
                                        reload_devices = true;
                                        "已切换默认线路".to_string()
                                    }
                                    Ok(RouteOpResult::Removed { routes }) => {
                                        s.device_routes = routes;
                                        "备用线路已删除".to_string()
                                    }
                                    Ok(RouteOpResult::Added { routes }) => {
                                        s.device_routes = routes;
                                        s.route_add_addr.clear();
                                        s.route_add_label.clear();
                                        "已添加备用线路".to_string()
                                    }
                                    Ok(RouteOpResult::FixedChanged { fixed }) => {
                                        s.device_routes_fixed = fixed;
                                        "线路模式已更新".to_string()
                                    }
                                    Err(err) => err,
                                }
                            };
                            if reload_devices {
                                spawn_load_devices(state);
                            }
                            announce(state, message);
                        }
                        UiEvent::QrImported(res) => {
                            state.write().qr_import_busy = false;
                            match res {
                                Ok(qr_import::Import::Invitation(addr)) => {
                                    let mut st = state.write();
                                    st.new_invite_input = (*addr).clone();
                                    st.new_addr_input = (*addr).clone();
                                    st.new_conn_tab = NewConnTab::Invite;
                                    st.new_addr_error.clear();
                                    drop(st);
                                    announce(state, "已识别 PiuLink 邀请二维码");
                                }
                                Ok(qr_import::Import::Presentation { authority, address }) => {
                                    spawn_open_url(address.as_str().to_owned());
                                    announce(state, format!("已在浏览器打开 {authority} 演示页"));
                                }
                                Ok(qr_import::Import::Cancelled) => {}
                                Err(err) => {
                                    state.write().new_addr_error = err.to_string();
                                    announce(state, err);
                                }
                            }
                        }
                        UiEvent::LocalHost { gen, poll } => {
                            let mut s = state.write();
                            if gen != s.local_host_gen {
                                continue;
                            }
                            if let LocalHostPoll::Ready(summary) | LocalHostPoll::Offline(summary) =
                                poll
                            {
                                if !s.host_port_dirty {
                                    let port = if summary.host_port == 0 {
                                        crate::devices::DEFAULT_PORT
                                    } else {
                                        summary.host_port
                                    };
                                    s.host_port_custom_enabled =
                                        port != crate::devices::DEFAULT_PORT;
                                    s.host_port_input = port.to_string();
                                }
                                let new_approval = summary.approval_id.is_some()
                                    && summary.approval_id != s.local_host.approval_id;
                                s.local_host = summary;
                                if new_approval {
                                    #[cfg(windows)]
                                    crate::tray::show_main_window(false);
                                }
                            }
                        }
                        UiEvent::LocalInviteUpdated { result, notice } => {
                            let mut s = state.write();
                            s.local_host_busy = false;
                            match result {
                                Ok(summary) => {
                                    let active = summary.enabled || summary.link.is_some();
                                    s.local_host_gen += 1;
                                    s.local_host_gen_atomic
                                        .store(s.local_host_gen, Ordering::Release);
                                    let new_approval = summary.approval_id.is_some()
                                    && summary.approval_id != s.local_host.approval_id;
                                s.local_host = summary;
                                if new_approval {
                                    #[cfg(windows)]
                                    crate::tray::show_main_window(false);
                                }
                                    s.local_host_error.clear();
                                    drop(s);
                                    if active || notice == "已关闭本机邀请链接" {
                                        announce(state, notice);
                                    }
                                }
                                Err(err) => {
                                    let detail = err.clone();
                                    std::thread::spawn(move || settings::record_event_detail("app.error", detail));
                                    let localized = localize_host_error(&err, current_ui_locale(&s));
                                    s.local_host_error = localized.clone();
                                    s.public_toggle_rev = s.public_toggle_rev.saturating_add(1);
                                    drop(s);
                                    announce(state, localized);
                                }
                            }
                        }
                        UiEvent::LocalHostSettingsUpdated {
                            kind,
                            result,
                            notice,
                            clear_passwords,
                        } => {
                            let mut s = state.write();
                            s.local_host_busy = false;
                            match result {
                                Ok(summary) => {
                                    let port = if summary.host_port == 0 {
                                        crate::devices::DEFAULT_PORT
                                    } else {
                                        summary.host_port
                                    };
                                    s.local_host_gen += 1;
                                    s.local_host_gen_atomic
                                        .store(s.local_host_gen, Ordering::Release);
                                    let new_approval = summary.approval_id.is_some()
                                    && summary.approval_id != s.local_host.approval_id;
                                s.local_host = summary;
                                if new_approval {
                                    #[cfg(windows)]
                                    crate::tray::show_main_window(false);
                                }
                                    s.local_host_error.clear();
                                    s.host_pwd_error.clear();
                                    s.host_port_error.clear();
                                    s.host_port_dirty = false;
                                    s.host_port_custom_enabled =
                                        port != crate::devices::DEFAULT_PORT;
                                    s.host_port_input = port.to_string();
                                    if clear_passwords {
                                        clear_host_passwords(&mut s);
                                    }
                                    drop(s);
                                    announce(state, notice);
                                }
                                Err(err) => {
                                    let detail = err.clone();
                                    std::thread::spawn(move || settings::record_event_detail("app.error", detail));
                                    let localized = localize_host_error(&err, current_ui_locale(&s));
                                    match kind {
                                        HostUpdateKind::Password => {
                                            s.host_pwd_error = localized.clone();
                                        }
                                        HostUpdateKind::Public => {
                                            s.public_toggle_rev =
                                                s.public_toggle_rev.saturating_add(1);
                                        }
                                        HostUpdateKind::Port => {
                                            s.host_port_error = localized.clone();
                                            s.revert_host_port_controls();
                                        }
                                        HostUpdateKind::General => {}
                                    }
                                    s.local_host_error = localized.clone();
                                    drop(s);
                                    announce(state, localized);
                                }
                            }
                        }
                        UiEvent::AuthorizedDevicesLoaded { result, notice } => {
                            let mut s = state.write();
                            s.auth_devices_loading = false;
                            match result {
                                Ok(list) => {
                                    s.local_host.authorized_device_count =
                                        Some(u32::try_from(list.len()).unwrap_or(u32::MAX));
                                    s.auth_devices = list;
                                    s.auth_devices_error.clear();
                                    drop(s);
                                    if let Some(msg) = notice {
                                        announce(state, msg);
                                    }
                                }
                                Err(err) => {
                                    let localized = localize_host_error(&err, current_ui_locale(&s));
                                    s.auth_devices_error = localized;
                                }
                            }
                        }
                        UiEvent::HostLanguagesLoaded { result, notice } => match result {
                            Ok(langs) => {
                                state.write().host_languages = langs;
                                if let Some(msg) = notice {
                                    announce(state, msg);
                                }
                            }
                            Err(err) => {
                                let localized = {
                                    let mut st = state.write();
                                    let loc = localize_host_error(&err, current_ui_locale(&st));
                                    st.local_host_error = loc.clone();
                                    loc
                                };
                                announce(state, localized);
                            }
                        },
                        UiEvent::FileStatus(request, msg) => {
                            if state.read().is_current_receiver(&request) {
                                announce(state, msg);
                            }
                        }
                        UiEvent::FileProgress {
                            id,
                            progress,
                            detail,
                            status,
                        } => {
                            let mut s = state.write();
                            if let Some(item) = s.transfers.iter_mut().find(|t| t.id == id) {
                                item.progress = progress;
                                item.detail = detail;
                                item.status = status;
                            }
                        }
                        UiEvent::ReceiverStarted {
                            request,
                            device_name,
                            receiver,
                        } => {
                            let mut s = state.write();
                            if s.is_current_receiver(&request) {
                                s.receiver_port = Some(receiver.listener.port());
                                s.receiver = Some(receiver);
                                s.receiver_device = device_name;
                            }
                        }
                        UiEvent::ReceiverError(request, err) => {
                            if !state.read().is_current_receiver(&request) {
                                continue;
                            }
                            state.write().stop_receiver();
                            if state.read().modal == ModalKind::Transfer {
                                announce(state, err);
                            }
                        }
                        UiEvent::SshOutput(session, text) => {
                            let mut s = state.write();
                            if session == s.ssh_serial {
                                s.ssh_lines = text.lines().map(str::to_owned).collect();
                            }
                        }
                        UiEvent::SshStatus {
                            session,
                            connected,
                            message,
                            trust_required,
                        } => {
                            let mut s = state.write();
                            if session != s.ssh_serial {
                                continue;
                            }
                            s.ssh_connecting = false;
                            s.ssh_connected = connected;
                            s.ssh_status = message;
                            s.ssh_pending_trust = trust_required;
                            if !connected {
                                s.ssh_input_tx = None;
                            }
                        }
                        UiEvent::SshPublicKey(res) => match res {
                            Ok(pub_key) => {
                                if copy_text(&pub_key) {
                                    announce(state, "已复制本机 SSH 公钥");
                                } else {
                                    announce(state, "无法写入剪贴板");
                                }
                            }
                            Err(err) => announce(state, err),
                        },
                        UiEvent::LogsLoaded(res) => {
                            let mut s = state.write();
                            s.logs_loading = false;
                            s.logs_text = match res {
                                Ok(txt) if txt.trim().is_empty() => "暂无客户端日志。".to_string(),
                                Ok(txt) => txt,
                                Err(err) => err,
                            };
                        }
                        UiEvent::DiagnosticsPreviewReady(description, res) => {
                            let mut s = state.write();
                            s.diag_busy = false;
                            if s.diag_desc != description {
                                continue;
                            }
                            match res {
                                Ok(preview) => {
                                    s.diag_preview = preview;
                                    s.diag_confirm_open = true;
                                    s.diag_result.clear();
                                }
                                Err(err) => {
                                    s.diag_confirm_open = false;
                                    s.diag_result = err;
                                }
                            }
                        }
                        UiEvent::DiagnosticsUploaded(res) => {
                            let mut s = state.write();
                            s.diag_busy = false;
                            s.diag_result = match res {
                                Ok(receipt) => format!("诊断摘要已上传，回执编号：{receipt}"),
                                Err(err) => err,
                            };
                        }
                        UiEvent::HostCodecModesLoaded {
                            device_key,
                            codec_modes,
                            gamepad_modes,
                            displays,
                        } => {
                            let mut should_persist = false;
                            {
                                let mut s = state.write();
                                s.host_gamepad_modes.insert(device_key.clone(), gamepad_modes);
                                let is_selected = s
                                    .selected_device()
                                    .is_some_and(|d| d.target() == device_key);
                                if let Some(list) = displays {
                                    s.host_displays.insert(device_key.clone(), list.clone());
                                    if is_selected {
                                        s.displays = list;
                                    }
                                }
                                if let Some(modes) = codec_modes {
                                    s.host_codec_modes.insert(device_key.clone(), modes);
                                    if is_selected {
                                        let allowed = available_video_codecs(Some(modes));
                                        if !allowed.contains(&s.draft_settings.video_codec.as_str()) {
                                            s.draft_settings.video_codec = "auto".to_string();
                                            should_persist = true;
                                        }
                                    }
                                }
                            }
                            if should_persist {
                                persist_draft_settings(state);
                            }
                        }
                        UiEvent::SkillExported(res) => {
                            state.write().skill_export_busy = false;
                            match res {
                                Ok(Some(name)) => {
                                    announce(state, format!("已导出 AI 诊断 Skill 包：{name}"));
                                }
                                Ok(None) => {}
                                Err(err) => announce(state, err),
                            }
                        }
                        UiEvent::TransferFilesPicked { target, paths } => {
                            state.write().file_picker_busy = false;
                            match paths {
                                Ok(list) => start_send_paths(state, target, list),
                                Err(err) => announce(state, err),
                            }
                        }
                        UiEvent::UpdateChecked(res) => {
                            let mut s = state.write();
                            s.update_busy = false;
                            s.prepared_update = None;
                            match res {
                                Ok(Some(rel)) => {
                                    s.update_status = format!(
                                        "发现新版本 {}（{:.1} MB）",
                                        rel.version,
                                        rel.bytes as f64 / 1_048_576.0
                                    );
                                    s.update_release = Some(rel);
                                }
                                Ok(None) => {
                                    s.update_release = None;
                                    s.update_status = "当前已是最新版本。".to_string();
                                }
                                Err(err) => {
                                    s.update_status = err;
                                }
                            }
                        }
                        UiEvent::UpdateOpened(result) => {
                            let mut s = state.write();
                            s.update_busy = false;
                            s.update_status = match result {
                                Ok(()) => "已打开安装程序，请按向导完成升级。".into(),
                                Err(err) => {
                                    s.prepared_update = None;
                                    err
                                }
                            };
                        }
                        UiEvent::UpdatePrepared(res) => {
                            let mut s = state.write();
                            s.update_busy = false;
                            match res {
                                Ok((msg, path)) => {
                                    s.update_status = msg;
                                    s.prepared_update = Some(path);
                                }
                                Err(err) => {
                                    s.update_status = err;
                                    s.prepared_update = None;
                                }
                            }
                        }
                    }
                }
            });
        }
    });

    let s = state.read();
    let root_classes = s.root_classes();
    let home_class = s.home_page_class();
    let nav_dir_attr = match s.nav_dir {
        NavDirection::Forward => "forward",
        NavDirection::Back => "back",
    };
    let data_piu_theme = match s.matte_theme {
        settings::MatteTheme::Light => "light",
        settings::MatteTheme::Dark => "dark",
        settings::MatteTheme::System => {
            if settings::system_prefers_dark() {
                "dark"
            } else {
                "light"
            }
        }
    };
    let in_settings_cockpit = s.modal == ModalKind::Settings;
    let modal_open = s.modal != ModalKind::None && !in_settings_cockpit;
    let heavy_modal = matches!(s.modal, ModalKind::About);
    let win_classes = format!(
        "p-windows{}{}{}",
        if s.connecting { " p-connecting" } else { "" },
        if modal_open { " is-modal-open" } else { "" },
        if heavy_modal { " is-heavy-modal" } else { "" },
    );
    let menu_open = s.menu_open;
    let settings_menu_open = s.settings_menu_open;
    let toast = s.toast.clone();
    let toast_visible = s.toast_visible;
    let toast_serial = s.toast_serial;
    let approval_pending = s.local_host.approval_id.is_some();
    drop(s);

    rsx! {
        style { "{*FULL_MATTE_CSS}" }
        div {
            id: "piulink-demo",
            class: "{root_classes}",
            "data-piu-theme": "{data_piu_theme}",
            tabindex: "-1",
            onclick: move |_| {
                if state.read().menu_open || state.read().settings_menu_open {
                    let mut st = state.write();
                    st.menu_open = false;
                    st.settings_menu_open = false;
                }
            },
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    let has_modal = state.read().modal != ModalKind::None;
                    let has_menu = state.read().menu_open || state.read().settings_menu_open;
                    let connecting = state.read().connecting;
                    if has_menu {
                        let mut st = state.write();
                        st.menu_open = false;
                        st.settings_menu_open = false;
                    } else if has_modal {
                        let current_modal = state.read().modal.clone();
                        if current_modal == ModalKind::AuthPrompt {
                            send_prompt_decision(state, "cancel", None);
                            return;
                        }
                        let was_settings = current_modal == ModalKind::Settings;
                        {
                            let mut st = state.write();
                            if matches!(
                                st.modal,
                                ModalKind::Settings
                                    | ModalKind::HostPassword
                                    | ModalKind::UnlockCredential
                            ) {
                                clear_host_passwords(&mut st);
                            }
                            st.navigate_back_home();
                        }
                        if was_settings {
                            persist_draft_settings(state);
                        }
                    } else if connecting {
                        state.write().cancel_active_work();
                        announce(state, "已取消连接");
                    }
                }
            },
            div { id: "p-stage",
                div { class: "p-wallpaper", "aria-hidden": "true",
                    div { class: "p-wallpaper-fold p-fold-cool" }
                    div { class: "p-wallpaper-fold p-fold-light" }
                    div { class: "p-wallpaper-fold p-fold-warm" }
                }
                section { id: "p-window", class: "{win_classes}", "aria-label": "PiuLink",
                    header {
                        id: "p-titlebar",
                        onmousedown: move |_| {
                            window().drag();
                        },
                        ondoubleclick: move |_| {
                            let win = window();
                            win.set_maximized(!win.is_maximized());
                        },
                        div { class: "p-brand-wrap",
                            button {
                                r#type: "button",
                                class: "p-brand-btn",
                                "aria-label": "关于 PiuLink · 开源与交流",
                                onmousedown: move |e| e.stop_propagation(),
                                ondoubleclick: move |e| e.stop_propagation(),
                                onclick: move |e| {
                                    e.stop_propagation();
                                    let mut st = state.write();
                                    st.menu_open = false;
                                    st.navigate_to_modal(ModalKind::About);
                                },
                                span { class: "p-brand-icon",
                                    PiuLinkMark { size: 17 }
                                }
                                span { "PiuLink" }
                                span { class: "p-brand-tag", "开源 · 关于" }
                            }
                            if in_settings_cockpit {
                                button {
                                    r#type: "button",
                                    class: "p-topbar-back",
                                    "data-act": "back-home",
                                    onmousedown: move |e| e.stop_propagation(),
                                    ondoubleclick: move |e| e.stop_propagation(),
                                    onclick: move |e| {
                                        e.stop_propagation();
                                        {
                                            let mut st = state.write();
                                            clear_host_passwords(&mut st);
                                            st.navigate_back_home();
                                        }
                                        persist_draft_settings(state);
                                    },
                                    "← 返回设备"
                                }
                            }
                            if approval_pending {
                                span { class: "p-badge p-badge-warn", "有待批准的本机连接" }
                            }
                        }
                        div {
                            class: "p-topbar-right",
                            onmousedown: move |e| e.stop_propagation(),
                            ondoubleclick: move |e| e.stop_propagation(),
                            div { class: "p-topbar-actions has-window-controls",
                                button {
                                    r#type: "button",
                                    class: "p-btn p-ghost",
                                    "data-act": "new",
                                    onclick: move |_| {
                                        let mut st = state.write();
                                        st.new_addr_error.clear();
                                        st.menu_open = false;
                                        st.navigate_to_modal(ModalKind::NewConnection);
                                    },
                                    Icon { kind: IconKind::Plus, size: 15 }
                                    span { "新连接" }
                                }
                                div { class: "p-settings-split",
                                    button {
                                        r#type: "button",
                                        class: if in_settings_cockpit || settings_menu_open { "p-settings-trigger is-active" } else { "p-settings-trigger" },
                                        "data-act": "settings",
                                        "aria-label": "设置",
                                        "aria-expanded": if settings_menu_open { "true" } else { "false" },
                                        onclick: move |e| {
                                            e.stop_propagation();
                                            let mut st = state.write();
                                            st.menu_open = false;
                                            st.settings_menu_open = !st.settings_menu_open;
                                        },
                                        Icon { kind: IconKind::Settings2, size: 15 }
                                        span { "设置" }
                                        Icon { kind: IconKind::ChevronDown, size: 13 }
                                    }
                                    if settings_menu_open {
                                        div {
                                            class: "p-settings-popover",
                                            style: "opacity: 1; visibility: visible; pointer-events: auto; transform: translateY(0) scale(1);",
                                            onclick: move |e| e.stop_propagation(),
                                            button {
                                                r#type: "button",
                                                class: "p-settings-pop-item",
                                                "data-act": "settings-menu-client",
                                                onclick: move |_| {
                                                    {
                                                        let mut st = state.write();
                                                        st.menu_open = false;
                                                        st.settings_menu_open = false;
                                                        st.sync_draft_from_selected();
                                                        st.set_settings_scope(SettingsScope::Client);
                                                        st.set_settings_tab(SettingsTab::Stream);
                                                        st.navigate_to_modal(ModalKind::Settings);
                                                    }
                                                    spawn_probe_host_codecs(state);
                                                },
                                                Icon { kind: IconKind::Monitor, size: 16 }
                                                span {
                                                    strong { "客户端偏好" }
                                                    small { "画面参数、外观主题与更新" }
                                                }
                                            }
                                            button {
                                                r#type: "button",
                                                class: "p-settings-pop-item",
                                                "data-act": "settings-menu-host",
                                                onclick: move |_| {
                                                    {
                                                        let mut st = state.write();
                                                        st.menu_open = false;
                                                        st.settings_menu_open = false;
                                                        st.set_settings_scope(SettingsScope::Host);
                                                        st.auth_devices_error.clear();
                                                        st.host_pwd_error.clear();
                                                        st.host_port_error.clear();
                                                        st.navigate_to_modal(ModalKind::Settings);
                                                    }
                                                    spawn_load_authorized_devices(state);
                                                    spawn_load_host_languages(state);
                                                },
                                                Icon { kind: IconKind::Shield, size: 16 }
                                                span {
                                                    strong { "本机被控中心" }
                                                    small { "超级屏拓扑、已配对设备与驱动" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            div {
                                class: "p-window-controls",
                                onclick: move |e| e.stop_propagation(),
                                button {
                                    r#type: "button",
                                    class: "p-icon-button",
                                    "aria-label": "最小化",
                                    onclick: move |_| {
                                        window().set_minimized(true);
                                    },
                                    Icon { kind: IconKind::Minus, size: 16 }
                                }
                                button {
                                    r#type: "button",
                                    class: "p-icon-button",
                                    "aria-label": "最大化或还原",
                                    onclick: move |_| {
                                        let win = window();
                                        win.set_maximized(!win.is_maximized());
                                    },
                                    Icon { kind: IconKind::Square, size: 14 }
                                }
                                button {
                                    r#type: "button",
                                    class: "p-icon-button",
                                    "aria-label": "关闭",
                                    onclick: move |_| {
                                        let hide_to_tray = std::env::var_os("PIULINK_MATTE_SMOKE").is_none()
                                            && !crate::tray::exit_requested();
                                        if hide_to_tray {
                                            unsafe {
                                                ShowWindow(
                                                    window().window.hwnd() as HWND,
                                                    windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE,
                                                );
                                            }
                                        } else {
                                            state.write().cancel_active_work();
                                            state.write().stop_receiver();
                                            state.write().disconnect_ssh();
                                            window().close();
                                        }
                                    },
                                    Icon { kind: IconKind::X, size: 16 }
                                }
                            }
                        }
                    }

                    main {
                        id: "p-home",
                        class: "{home_class}",
                        "data-nav-dir": "{nav_dir_attr}",
                        if in_settings_cockpit {
                            InWindowSettingsCockpit { state }
                        } else {
                            HomeContent { state }
                        }
                        HomeFooterBar { state }
                        div { class: "p-home-skill-hint",
                            span { "遇到问题了？用 AI 导出诊断 Skill 试着自己解决一下（上传日志前会先征求同意并供检查隐私）" }
                            button {
                                r#type: "button",
                                class: "p-home-skill-link",
                                title: "导出便携式 AI 诊断 Skill 包 (piulink-diagnose-skill.zip)",
                                onclick: move |_| trigger_export_skill(state),
                                "导出诊断 Skill"
                            }
                        }
                    }

                    if modal_open {
                        ModalOverlay { state }
                    }

                    if approval_pending {
                        HostApprovalModal { state }
                    }

                    if menu_open {
                        ContextMenu { state }
                    }

                    div {
                        key: "toast-{toast_serial}",
                        id: "p-toast",
                        class: if toast_visible { "is-visible pl-toast" } else { "" },
                        role: "status",
                        "aria-live": "polite",
                        hidden: !toast_visible,
                        "{toast}"
                    }
                }
            }
        }
    }
}

#[component]
fn DeviceArt() -> Element {
    let inner_svg = r#"<svg width="34" height="44" viewBox="0 0 34 44" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M11 10C14.3 7.2 19.7 7.2 23 10" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><path d="M13.5 14C15.5 12.2 18.5 12.2 20.5 14" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><rect x="11" y="18" width="12" height="19" rx="4" stroke="currentColor" stroke-width="1.8"/><circle cx="17" cy="24" r="2" fill="currentColor"/><path d="M15 31H19" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>"#;
    rsx! {
        div { class: "p-device-art", "aria-hidden": "true",
            div { class: "p-display-object",
                div { class: "p-glass-screen", dangerous_inner_html: "{inner_svg}" }
                div { class: "p-glass-neck" }
                div { class: "p-glass-foot" }
            }
        }
    }
}

fn super_screen_topology_svg(vdd_enabled: bool) -> String {
    let vdd_stroke = if vdd_enabled { "#8EC5D0" } else { "rgba(142, 197, 208, 0.42)" };
    let vdd_glow = if vdd_enabled { "rgba(142, 197, 208, 0.24)" } else { "rgba(142, 197, 208, 0.08)" };
    let phys_label = if vdd_enabled { "实体屏已自动熄灭" } else { "物理屏保持输出" };
    let phys_zzz = if vdd_enabled { "zZ" } else { "ON" };
    format!(
        r##"<svg viewBox="0 0 340 164" fill="none" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="超级屏与实体屏双屏拓扑">
  <defs>
    <linearGradient id="vddFill" x1="16" y1="36" x2="176" y2="132" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="{vdd_glow}"/>
      <stop offset="100%" stop-color="rgba(22, 42, 52, 0.48)"/>
    </linearGradient>
    <filter id="vddShadow" x="0" y="20" width="210" height="140" filterUnits="userSpaceOnUse">
      <feDropShadow dx="0" dy="0" stdDeviation="7" flood-color="{vdd_stroke}" flood-opacity="0.32"/>
    </filter>
  </defs>
  <!-- Connecting topology curves -->
  <path d="M104 38 V26 Q104 20 110 20 H164" stroke="rgba(142, 197, 208, 0.35)" stroke-width="1.3" stroke-dasharray="3 3"/>
  <path d="M138 148 H232 Q238 148 238 142 V124" stroke="rgba(142, 197, 208, 0.28)" stroke-width="1.3"/>
  <!-- Back physical monitor (dimmed / sleeping) -->
  <rect x="166" y="18" width="146" height="92" rx="10" fill="rgba(18, 28, 36, 0.72)" stroke="rgba(255, 255, 255, 0.18)" stroke-width="1.4"/>
  <rect x="174" y="26" width="130" height="76" rx="6" fill="rgba(14, 21, 27, 0.78)" stroke="rgba(255, 255, 255, 0.08)" stroke-width="1"/>
  <rect x="230" y="110" width="18" height="16" rx="2" fill="rgba(141, 161, 176, 0.26)"/>
  <rect x="210" y="126" width="58" height="6" rx="3" fill="rgba(141, 161, 176, 0.32)"/>
  <text x="239" y="57" text-anchor="middle" fill="#8DA1B0" font-size="14" font-weight="600" font-family="Inter, Segoe UI, sans-serif">{phys_zzz}</text>
  <text x="239" y="79" text-anchor="middle" fill="#8DA1B0" font-size="11" font-family="PingFang SC, Microsoft YaHei, sans-serif">{phys_label}</text>
  <!-- Front virtual super-screen monitor (glacier glow) -->
  <g filter="url(#vddShadow)">
    <rect x="22" y="38" width="166" height="102" rx="12" fill="url(#vddFill)" stroke="{vdd_stroke}" stroke-width="2"/>
  </g>
  <rect x="32" y="48" width="146" height="82" rx="7" fill="rgba(14, 26, 34, 0.52)" stroke="rgba(142, 197, 208, 0.28)" stroke-width="1"/>
  <rect x="40" y="56" width="54" height="32" rx="4" fill="rgba(142, 197, 208, 0.12)" stroke="rgba(142, 197, 208, 0.22)" stroke-width="0.9"/>
  <rect x="100" y="56" width="70" height="32" rx="4" fill="rgba(142, 197, 208, 0.10)" stroke="rgba(142, 197, 208, 0.20)" stroke-width="0.9"/>
  <rect x="40" y="94" width="130" height="28" rx="4" fill="rgba(142, 197, 208, 0.08)" stroke="rgba(142, 197, 208, 0.16)" stroke-width="0.9"/>
  <rect x="42" y="75" width="126" height="26" rx="6" fill="rgba(14, 21, 27, 0.84)" stroke="{vdd_stroke}" stroke-width="1"/>
  <text x="105" y="92" text-anchor="middle" fill="#F1F5F9" font-size="11" font-weight="600" font-family="PingFang SC, Microsoft YaHei, sans-serif">超级屏 · 独立虚拟桌面</text>
  <rect x="95" y="140" width="20" height="14" rx="2" fill="rgba(142, 197, 208, 0.42)"/>
  <rect x="74" y="154" width="62" height="6" rx="3" fill="rgba(142, 197, 208, 0.56)"/>
</svg>"##
    )
}

#[component]
fn InWindowSettingsCockpit(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let scope = s.settings_scope;
    let view_gen = s.view_transition_gen;
    let exe_path = s.exe_path.clone();
    let host = s.local_host.clone();
    let busy = s.local_host_busy;
    let local_host_err = s.local_host_error.clone();
    let public_rev = s.public_toggle_rev;
    drop(s);

    let machine_name = std::env::var("COMPUTERNAME")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "ATIPiu-Host".to_string());
    let port_now = if host.host_port == 0 {
        crate::devices::DEFAULT_PORT
    } else {
        host.host_port
    };
    let primary_ip = host
        .addresses
        .first()
        .cloned()
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let service_on = host.enabled || host.link.is_some();
    let link_text = host.link.as_ref().map(|l| (**l).clone());

    let exe_copy = exe_path.clone();
    let exe_qr = exe_path.clone();
    let exe_toggle = exe_path;

    rsx! {
        div { id: "p-home-content",
            div {
                key: "cockpit-{view_gen}",
                class: "p-cockpit-shell pl-page-forward",

                // Unified in-window scope switcher: 本机被控中心 | 客户端偏好
                div {
                    class: "p-cockpit-scope-bar",
                    style: "display: flex; align-items: center; justify-content: flex-start; margin-bottom: 10px;",
                    div {
                        class: "p-bento-seg",
                        role: "tablist",
                        "aria-label": "设置模块切换",
                        button {
                            r#type: "button",
                            role: "tab",
                            "aria-selected": if scope == SettingsScope::Host { "true" } else { "false" },
                            class: if scope == SettingsScope::Host { "p-bento-seg-btn is-active" } else { "p-bento-seg-btn" },
                            "data-act": "cockpit-scope-host",
                            onclick: move |_| {
                                {
                                    let mut st = state.write();
                                    st.settings_menu_open = false;
                                    st.set_settings_scope(SettingsScope::Host);
                                    st.auth_devices_error.clear();
                                    st.host_pwd_error.clear();
                                    st.host_port_error.clear();
                                }
                                spawn_load_authorized_devices(state);
                                spawn_load_host_languages(state);
                            },
                            "本机被控中心"
                        }
                        button {
                            r#type: "button",
                            role: "tab",
                            "aria-selected": if scope == SettingsScope::Client { "true" } else { "false" },
                            class: if scope == SettingsScope::Client { "p-bento-seg-btn is-active" } else { "p-bento-seg-btn" },
                            "data-act": "cockpit-scope-client",
                            onclick: move |_| {
                                {
                                    let mut st = state.write();
                                    st.settings_menu_open = false;
                                    st.sync_draft_from_selected();
                                    st.set_settings_scope(SettingsScope::Client);
                                }
                                spawn_probe_host_codecs(state);
                            },
                            "客户端偏好"
                        }
                    }
                }

                if scope == SettingsScope::Client {
                    section {
                        class: "p-bento-card p-cockpit-client-card",
                        "aria-label": "客户端偏好",
                        style: "padding: 16px 20px; display: flex; flex-direction: column; gap: 10px;",
                        { render_client_settings_only(state) }
                    }
                } else {
                // Region 1: Single Top Status Glass Bar
                section { class: "p-host-status-bar", "aria-label": "本机被控状态",
                    div { class: "p-host-status-left",
                        span {
                            class: if host.ready { "p-host-orb" } else { "p-host-orb is-offline" },
                            span { class: if host.ready { "p-host-orb-dot pl-status-dot-live" } else { "p-host-orb-dot" } }
                        }
                        strong { class: "p-host-machine-name", "{machine_name}" }
                        span {
                            class: if host.ready { "p-status-pill-ok" } else { "p-status-pill-ok is-offline" },
                            span { class: if host.ready { "p-dot online" } else { "p-dot" } }
                            if host.ready {
                                span { "被控服务运行中 · {primary_ip}:{port_now}" }
                            } else if !host.installed {
                                span { "未检测到本机被控组件 · :{port_now}" }
                            } else {
                                span { "正在启动被控服务 · :{port_now}" }
                            }
                        }
                    }
                    div { class: "p-host-status-right",
                        button {
                            r#type: "button",
                            class: "p-host-pill-primary",
                            "data-act": "bento-copy-invite",
                            disabled: busy,
                            onclick: move |_| {
                                if let Some(link) = link_text.clone() {
                                    if copy_text(&link) {
                                        state.write().invite_copied = true;
                                        announce(state, "已复制本机邀请链接");
                                    }
                                } else {
                                    if !host.has_password {
                                        prompt_set_host_password_first(state, false);
                                        return;
                                    }
                                    state.write().local_host_busy = true;
                                    let exe = exe_copy.clone();
                                    let tx = state.read().tx.clone();
                                    std::thread::spawn(move || {
                                        let stop = AtomicBool::new(false);
                                        let result = settings::enable_local_invite(&exe, &stop);
                                        if let Ok(ref summary) = result {
                                            if let Some(ref l) = summary.link {
                                                let _ = copy_text(l);
                                            }
                                        }
                                        let _ = tx.send(UiEvent::LocalInviteUpdated {
                                            result,
                                            notice: "已开启并复制邀请链接",
                                        });
                                    });
                                }
                            },
                            Icon { kind: IconKind::Copy, size: 14 }
                            span { "复制邀请" }
                        }
                        button {
                            r#type: "button",
                            class: "p-host-pill-glass",
                            "data-act": "bento-qr",
                            onclick: move |_| {
                                let should_enable = {
                                    let mut st = state.write();
                                    st.invite_copied = false;
                                    st.navigate_to_modal(ModalKind::HostInviteQr);
                                    let auto_enable = st.local_host.has_password
                                        && st.local_host.link.is_none()
                                        && !st.local_host_busy;
                                    if auto_enable {
                                        st.local_host_busy = true;
                                    }
                                    auto_enable
                                };
                                if should_enable {
                                    let exe = exe_qr.clone();
                                    let tx = state.read().tx.clone();
                                    std::thread::spawn(move || {
                                        let stop = AtomicBool::new(false);
                                        let result = settings::enable_local_invite(&exe, &stop);
                                        let _ = tx.send(UiEvent::LocalInviteUpdated {
                                            result,
                                            notice: "已开启并生成邀请二维码",
                                        });
                                    });
                                }
                            },
                            Icon { kind: IconKind::QrCode, size: 14 }
                            span { "二维码" }
                        }
                        label { class: "p-host-service-toggle",
                            for _k in [format!("bento-svc-{}-{}", public_rev, service_on)] {
                                {
                                    let exe_toggle = exe_toggle.clone();
                                    rsx! {
                                        input {
                                            key: "{_k}",
                                            class: "p-switch",
                                            r#type: "checkbox",
                                            "data-act": "bento-service-toggle",
                                            "aria-label": "服务开启",
                                            disabled: busy || !host.installed,
                                            checked: service_on,
                                            onchange: move |e| {
                                                let turn_on = e.checked();
                                                if turn_on && !host.has_password {
                                                    prompt_set_host_password_first(state, false);
                                                    return;
                                                }
                                                {
                                                    let mut st = state.write();
                                                    st.local_host.enabled = turn_on;
                                                    st.local_host_busy = true;
                                                    st.invite_copied = false;
                                                }
                                                let exe = exe_toggle.clone();
                                                let tx = state.read().tx.clone();
                                                std::thread::spawn(move || {
                                                    let stop = AtomicBool::new(false);
                                                    let (result, notice) = if turn_on {
                                                        (settings::enable_local_invite(&exe, &stop), "已开启被控服务与邀请")
                                                    } else {
                                                        (settings::disable_local_invite(&exe, &stop), "已暂停本机邀请服务")
                                                    };
                                                    let _ = tx.send(UiEvent::LocalInviteUpdated { result, notice });
                                                });
                                            },
                                        }
                                    }
                                }
                            }
                            span { "服务开启" }
                        }
                    }
                }

                // Single Error Banner
                if !local_host_err.is_empty() {
                    {
                        let err_for_upload = local_host_err.clone();
                        rsx! {
                            div { class: "p-banner p-error", role: "alert",
                                Icon { kind: IconKind::CircleAlert, size: 15 }
                                span { "{local_host_err}" }
                                button {
                                    r#type: "button",
                                    class: "p-text-button",
                                    onclick: move |_| open_diagnostics_upload(state, err_for_upload.clone()),
                                    Icon { kind: IconKind::Upload, size: 13 }
                                    span { "上传日志" }
                                }
                            }
                        }
                    }
                }

                // Clean 5-Tab Host & Stream Engine Settings directly below the top status strip
                { render_host_settings_body(state) }
                }
            }
        }
    }
}

fn render_host_overview_bento(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let exe_path = s.exe_path.clone();
    let host = s.local_host.clone();
    let auth_devices = s.auth_devices.clone();
    let auth_loading = s.auth_devices_loading;
    let auth_err = s.auth_devices_error.clone();
    let static_low_hz = s.host_static_low_hz;
    let encoder_mode = s.host_encoder_mode.clone();
    let draft_display = s.draft_display.clone().unwrap_or_else(|| "DISPLAY1".to_string());
    let displays = s.displays_for_selected().to_vec();
    let audio_cfg = s.draft_settings.audio_configuration.clone();
    let upd_busy = s.update_busy;
    let upd_status = s.update_status.clone();
    let public_rev = s.public_toggle_rev;
    let tx = s.tx.clone();
    drop(s);

    let ver_label = settings::installed_version_label(&exe_path);
    let topology_svg = super_screen_topology_svg(host.vdd_enabled);
    let exe_p2p = exe_path.clone();
    let exe_upd = exe_path;
    let tx_p2p = tx;

    let display_options: Vec<(String, String)> = if displays.is_empty() {
        vec![
            ("DISPLAY1".to_string(), "DISPLAY1 · 2560×1440".to_string()),
            ("VDD_SUPER".to_string(), "超级屏 · 虚拟桌面".to_string()),
        ]
    } else {
        displays
            .iter()
            .map(|d| {
                let res = match (d.width, d.height) {
                    (Some(w), Some(h)) => format!("{} · {w}×{h}", d.name),
                    _ => d.name.clone(),
                };
                (d.device_id.clone(), res)
            })
            .collect()
    };

    rsx! {
        div { class: "p-bento-grid p-bento-span-2",
            // Left Tall Card (48%): 显示与超级屏
            section { class: "p-bento-card p-bento-display", "aria-label": "显示与超级屏",
                div { class: "p-bento-card-head",
                    Icon { kind: IconKind::Monitor, size: 16 }
                    span { "显示与超级屏" }
                }
                div { class: "p-super-topology", dangerous_inner_html: "{topology_svg}" }
                div { class: "p-bento-toggle-pair",
                    label { class: "p-bento-toggle-item",
                        span { "超级屏隔离" }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            "data-act": "bento-vdd-isolation",
                            "aria-label": "超级屏隔离",
                            checked: host.vdd_enabled,
                            onchange: move |e| {
                                let on = e.checked();
                                state.write().local_host.vdd_enabled = on;
                                spawn_host_pref(state, "exclusiveDisplay", on, "已更新超级屏隔离策略");
                            },
                        }
                    }
                    span { class: "p-bento-vdiv", "aria-hidden": "true" }
                    label { class: "p-bento-toggle-item",
                        span { "静态 10Hz 降载" }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            "data-act": "bento-static-10hz",
                            "aria-label": "静态 10Hz 降载",
                            checked: static_low_hz,
                            onchange: move |e| {
                                let on = e.checked();
                                state.write().host_static_low_hz = on;
                                spawn_host_pref(state, "staticLowHz", on, "已更新静态 10Hz 降载策略");
                            },
                        }
                    }
                }
                div { class: "p-bento-control-row",
                    span { "默认显示器" }
                    select {
                        class: "p-bento-select",
                        "data-act": "bento-default-display",
                        "aria-label": "默认显示器",
                        value: "{draft_display}",
                        onchange: move |e| {
                            let val = e.value();
                            state.write().draft_display = Some(val);
                            persist_draft_settings(state);
                            announce(state, "已更新默认显示器");
                        },
                        for (id, label) in display_options.iter() {
                            option { value: "{id}", selected: draft_display == *id, "{label}" }
                        }
                    }
                }
                div { class: "p-bento-control-row",
                    span { "硬件编码" }
                    div { class: "p-bento-seg", role: "group", "aria-label": "硬件编码",
                        for (code, label) in [("auto", "自动"), ("nvenc", "NVENC"), ("qsv", "QSV"), ("software", "软件")] {
                            button {
                                r#type: "button",
                                class: if encoder_mode == code { "p-bento-seg-btn is-active" } else { "p-bento-seg-btn" },
                                "data-act": "bento-encoder-{code}",
                                onclick: move |_| {
                                    {
                                        let mut st = state.write();
                                        st.host_encoder_mode = code.to_string();
                                        st.draft_settings.video_codec = match code {
                                            "auto" => "auto".to_string(),
                                            "nvenc" | "qsv" => "hevc".to_string(),
                                            _ => "h264".to_string(),
                                        };
                                    }
                                    persist_draft_settings(state);
                                    announce(state, format!("已切换编码模式：{label}"));
                                },
                                "{label}"
                            }
                        }
                    }
                }
            }

            // Right Column (52%): Security + Audio/Network/Engine
            div { class: "p-bento-col",
                // Right Top Card: 安全与已配对设备 (single authoritative scrollable list)
                section { class: "p-bento-card p-bento-security", "aria-label": "安全与已配对设备",
                    div { class: "p-bento-card-head",
                        Icon { kind: IconKind::Shield, size: 16 }
                        span { "安全与已配对设备 ({auth_devices.len()})" }
                    }
                    if !auth_err.is_empty() {
                        p { class: "p-form-error", style: "margin: 0 0 8px;", "{auth_err}" }
                    }
                    div { class: "p-bento-device-list", style: "max-height: 220px; overflow-y: auto;",
                        if auth_loading && auth_devices.is_empty() {
                            p { class: "p-note", style: "margin: 0;", "正在读取已配对设备…" }
                        } else if auth_devices.is_empty() {
                            p { class: "p-note", style: "margin: 0;", "暂无已配对设备 · 扫码或输入连接密码配对后显示" }
                        } else {
                            for dev in auth_devices.iter().cloned() {
                                {
                                    let fp_trust = dev.fingerprint.clone();
                                    let fp_act = dev.fingerprint.clone();
                                    let trusted = dev.trusted;
                                    let has_pwd = host.has_password;
                                    let is_online = dev.trusted && host.active_stream_count > 0;
                                    let status_label = if is_online {
                                        "在线"
                                    } else if dev.trusted {
                                        "自动信任"
                                    } else {
                                        "需确认"
                                    };
                                    let btn_label = if is_online { "断开" } else { "移除" };
                                    let show_trust_prompt = !trusted
                                        && state.read().trust_pwd_target_fp.as_deref() == Some(dev.fingerprint.as_str());
                                    let fp_confirm = dev.fingerprint.clone();
                                    let trust_pwd_val = if show_trust_prompt {
                                        state.read().host_action_pwd_input.clone()
                                    } else {
                                        String::new()
                                    };
                                    rsx! {
                                        div { class: "p-bento-device-row", style: "flex-wrap: wrap;",
                                            div { class: "p-bento-device-info",
                                                Icon { kind: IconKind::Monitor, size: 15 }
                                                strong { "{dev.name}" }
                                                span { class: "p-bento-device-state", "· {status_label}" }
                                                span { class: if is_online || dev.trusted { "p-dot online" } else { "p-dot" } }
                                            }
                                            div { style: "display: inline-flex; align-items: center; gap: 6px;",
                                                button {
                                                    r#type: "button",
                                                    class: "p-bento-mini-btn",
                                                    "data-act": "bento-device-trust",
                                                    disabled: auth_loading,
                                                    onclick: move |_| {
                                                        if !trusted && !has_pwd {
                                                            prompt_set_host_password_first(state, true);
                                                            return;
                                                        }
                                                        if !trusted {
                                                            let mut st = state.write();
                                                            if st.trust_pwd_target_fp.as_deref() == Some(fp_trust.as_str()) {
                                                                st.trust_pwd_target_fp = None;
                                                                st.host_action_pwd_input.zeroize();
                                                            } else {
                                                                st.trust_pwd_target_fp = Some(fp_trust.clone());
                                                                st.host_action_pwd_input.zeroize();
                                                                st.auth_devices_error.clear();
                                                            }
                                                            return;
                                                        }
                                                        spawn_change_authorized_device(
                                                            state,
                                                            fp_trust.clone(),
                                                            "revokeDeviceTrust",
                                                            None,
                                                            "已取消自动信任",
                                                        );
                                                    },
                                                    if trusted { "取消信任" } else if show_trust_prompt { "收起" } else { "设为信任" }
                                                }
                                                button {
                                                    r#type: "button",
                                                    class: if is_online { "p-bento-mini-btn" } else { "p-bento-mini-btn is-danger" },
                                                    "data-act": "bento-device-action",
                                                    disabled: auth_loading,
                                                    onclick: move |_| {
                                                        if is_online {
                                                            spawn_host_action(state, "disconnectStream", "已断开当前远端连接");
                                                        } else {
                                                            spawn_change_authorized_device(
                                                                state,
                                                                fp_act.clone(),
                                                                "removeDevice",
                                                                None,
                                                                "已移除该设备授权",
                                                            );
                                                        }
                                                    },
                                                    "{btn_label}"
                                                }
                                            }
                                            if show_trust_prompt {
                                                div { style: "display: flex; width: 100%; gap: 6px; margin-top: 8px; align-items: center;",
                                                    input {
                                                        class: "p-field",
                                                        style: "flex: 1; min-width: 140px; height: 32px; font-size: 12px;",
                                                        r#type: "password",
                                                        placeholder: "输入本机访问密码以确认永久信任",
                                                        value: "{trust_pwd_val}",
                                                        oninput: move |e| {
                                                            let mut st = state.write();
                                                            st.host_action_pwd_input = e.value();
                                                            st.auth_devices_error.clear();
                                                        },
                                                    }
                                                    button {
                                                        r#type: "button",
                                                        class: "p-btn p-primary",
                                                        style: "height: 32px; padding: 0 12px; font-size: 12px;",
                                                        disabled: auth_loading,
                                                        onclick: move |_| {
                                                            let pwd = effective_host_action_password(&state.read());
                                                            if pwd.is_empty() {
                                                                state.write().auth_devices_error = "请输入本机访问密码以确认永久信任。".to_string();
                                                                return;
                                                            }
                                                            {
                                                                let mut st = state.write();
                                                                st.trust_pwd_target_fp = None;
                                                                st.host_action_pwd_input.zeroize();
                                                            }
                                                            spawn_change_authorized_device(
                                                                state,
                                                                fp_confirm.clone(),
                                                                "trustDevice",
                                                                Some(pwd),
                                                                "已设为自动信任",
                                                            );
                                                        },
                                                        "确认信任"
                                                    }
                                                    button {
                                                        r#type: "button",
                                                        class: "p-btn p-secondary",
                                                        style: "height: 32px; padding: 0 10px; font-size: 12px;",
                                                        onclick: move |_| {
                                                            let mut st = state.write();
                                                            st.trust_pwd_target_fp = None;
                                                            st.host_action_pwd_input.zeroize();
                                                            st.auth_devices_error.clear();
                                                        },
                                                        "取消"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    div { class: "p-bento-sec-footer",
                        div { class: "p-bento-pwd-group",
                            span {
                                if host.has_password { "访问密码 · ••••••••" } else { "访问密码 · 未设置" }
                            }
                            button {
                                r#type: "button",
                                class: "p-bento-mini-btn",
                                "data-act": "bento-edit-password",
                                onclick: move |_| {
                                    let mut st = state.write();
                                    st.host_pwd_error.clear();
                                    st.host_pwd_confirm_disconnect = st.local_host.has_password
                                        || st.local_host.active_stream_count > 0
                                        || !st.local_host.ready;
                                    st.navigate_to_modal(ModalKind::HostPassword);
                                },
                                "修改"
                            }
                        }
                        label { class: "p-bento-inline-switch",
                            span { "锁屏无感唤醒代理" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                "data-act": "bento-lock-wake",
                                "aria-label": "锁屏无感唤醒代理",
                                checked: host.session_guardian,
                                onchange: move |e| {
                                    let on = e.checked();
                                    state.write().local_host.session_guardian = on;
                                    spawn_host_pref(state, "sessionGuardian", on, "已更新锁屏无感唤醒代理");
                                },
                            }
                        }
                    }
                }

                // Right Bottom Card: 音频、网络与驱动引擎
                section { class: "p-bento-card p-bento-engine", "aria-label": "音频、网络与驱动引擎",
                    div { class: "p-bento-card-head",
                        Icon { kind: IconKind::Volume2, size: 16 }
                        span { "音频、网络与驱动引擎" }
                    }
                    div { class: "p-bento-control-row", style: "padding-top: 2px;",
                        span { "音频路由" }
                        select {
                            class: "p-bento-select",
                            "data-act": "bento-audio-route",
                            "aria-label": "音频路由",
                            value: "{audio_cfg}",
                            onchange: move |e| {
                                state.write().draft_settings.audio_configuration = e.value();
                                persist_draft_settings(state);
                                announce(state, "已更新音频路由配置");
                            },
                            option { value: "stereo", selected: audio_cfg == "stereo" || audio_cfg.is_empty(), "自动 · 支持 5.1/7.1" }
                            option { value: "5.1-surround", selected: audio_cfg == "5.1-surround", "5.1 环绕声" }
                            option { value: "7.1-surround", selected: audio_cfg == "7.1-surround", "7.1 环绕声" }
                        }
                    }
                    div { class: "p-bento-control-row",
                        span { "虚拟手柄" }
                        button {
                            r#type: "button",
                            class: "p-vigem-pill",
                            "data-act": "bento-vigem-status",
                            onclick: move |_| {
                                spawn_refresh_host_all(state);
                                announce(state, "已刷新虚拟手柄与驱动引擎状态");
                            },
                            span { class: "p-dot online" }
                            span { "ViGEm 已就绪" }
                        }
                    }
                    div { class: "p-bento-engine-footer",
                        label { class: "p-bento-inline-switch",
                            span { "P2P 直连穿透" }
                            for _k in [format!("bento-p2p-{}-{}", public_rev, host.public_enabled)] {
                                {
                                    let exe_p2p = exe_p2p.clone();
                                    let tx_p2p = tx_p2p.clone();
                                    rsx! {
                                        input {
                                            key: "{_k}",
                                            class: "p-switch",
                                            r#type: "checkbox",
                                            "data-act": "bento-p2p",
                                            "aria-label": "P2P 直连穿透",
                                            checked: host.public_enabled,
                                            onchange: move |e| {
                                                let desired = e.checked();
                                                if desired && !host.has_password {
                                                    prompt_set_host_password_first(state, false);
                                                    return;
                                                }
                                                let pwd = effective_host_action_password(&state.read());
                                                state.write().local_host.public_enabled = desired;
                                                let exe = exe_p2p.clone();
                                                let tx = tx_p2p.clone();
                                                std::thread::spawn(move || {
                                                    let stop = AtomicBool::new(false);
                                                    let result = settings::set_local_public(
                                                        &exe,
                                                        desired,
                                                        if pwd.is_empty() { None } else { Some(&pwd) },
                                                        &stop,
                                                    );
                                                    let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                                        kind: HostUpdateKind::Public,
                                                        result,
                                                        notice: if desired { "已开启 P2P 直连穿透" } else { "已关闭 P2P 直连穿透" },
                                                        clear_passwords: false,
                                                    });
                                                });
                                            },
                                        }
                                    }
                                }
                            }
                        }
                        label { class: "p-bento-inline-switch",
                            span { "开机自启" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                "data-act": "bento-autostart",
                                "aria-label": "开机自启",
                                checked: host.auto_start,
                                onchange: move |e| {
                                    let on = e.checked();
                                    state.write().local_host.auto_start = on;
                                    spawn_host_pref(state, "autoStart", on, "已更新开机自启设置");
                                },
                            }
                        }
                        div { class: "p-bento-ver-group",
                            span { "整包 v{ver_label}" }
                            button {
                                r#type: "button",
                                class: "p-bento-mini-btn",
                                "data-act": "bento-check-update",
                                disabled: upd_busy,
                                onclick: move |_| {
                                    {
                                        let mut st = state.write();
                                        st.update_busy = true;
                                        st.update_status = "正在检查更新…".to_string();
                                    }
                                    let exe = exe_upd.clone();
                                    let tx = state.read().tx.clone();
                                    std::thread::spawn(move || {
                                        let cancel = AtomicBool::new(false);
                                        let res = settings::check_for_update(&exe, &cancel);
                                        let _ = tx.send(UiEvent::UpdateChecked(res));
                                    });
                                    announce(state, "正在检查整包更新…");
                                },
                                if upd_busy { "检查中…" } else { "检查更新" }
                            }
                            button {
                                r#type: "button",
                                class: "p-bento-mini-btn",
                                "data-act": "bento-client-prefs",
                                onclick: move |_| {
                                    {
                                        let mut st = state.write();
                                        st.sync_draft_from_selected();
                                        st.set_settings_scope(SettingsScope::Client);
                                        st.set_settings_tab(SettingsTab::Appearance);
                                        st.navigate_to_modal(ModalKind::Settings);
                                    }
                                    spawn_probe_host_codecs(state);
                                },
                                "客户端偏好"
                            }
                        }
                    }
                    if !upd_status.is_empty() {
                        p { class: "p-note", style: "margin-top: 8px;", "{upd_status}" }
                    }
                }
            }
        }
    }
}

#[component]
fn HomeContent(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let active = s.selected_device().cloned();
    let others: Vec<Device> = active
        .as_ref()
        .map(|d| {
            s.devices
                .iter()
                .filter(|x| x.target() != d.target())
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let connecting = s.connecting;
    let streaming_ready = s.is_streaming_selected_device() && s.is_active_stream_ready();
    let busy = s.busy;
    let progress = s.progress;
    let connection_text = s.connection_text.clone();
    let error = s.error.clone();
    drop(s);

    let progress_pct = active.as_ref().map(|_| (progress * 100.0).round() as i32).unwrap_or(0);
    let progress_style = format!("transform: scaleX({progress});");
    let total_devices = usize::from(active.is_some()) + others.len();
    let shell_class = if total_devices <= 3 {
        "p-home-shell is-few-devices"
    } else {
        "p-home-shell is-many-devices"
    };
    let others_grid_class = if others.len() > 6 {
        "p-device-grid is-compact"
    } else {
        "p-device-grid"
    };

    rsx! {
        div { id: "p-home-content",
            div { class: "{shell_class}",
                h2 { class: "p-home-label", "设备" }
                div { class: "p-home-top",
                    if let Some(d) = active {
                        {
                            let target = d.target().to_owned();
                            let target_menu = target.clone();
                            let dev_name_menu = d.name.clone();
                            let connect_label = if connecting {
                                if connection_text.is_empty() {
                                    "正在连接…".to_string()
                                } else {
                                    connection_text.clone()
                                }
                            } else if streaming_ready {
                                "串流中（选其他主机可多开）".to_string()
                            } else if !error.is_empty() {
                                "重新连接".to_string()
                            } else {
                                "连接桌面".to_string()
                            };
                            rsx! {
                                section { class: "p-hero-card",
                                    button {
                                        r#type: "button",
                                        id: "p-feature-menu",
                                        class: "p-icon-button p-hero-more",
                                        disabled: busy && !connecting,
                                        title: String::from(if busy && !connecting { "当前有其他操作正在进行，请稍候" } else { "更多操作" }),
                                        "aria-label": "{dev_name_menu}的更多操作",
                                        onclick: move |e| {
                                            e.stop_propagation();
                                            let coords = e.data().client_coordinates();
                                            open_device_menu(state, target_menu.clone(), coords.x, coords.y);
                                        },
                                        Icon { kind: IconKind::Ellipsis, size: 18 }
                                    }
                                    div { class: "p-hero",
                                        div { class: "p-hero-text",
                                            div { class: "p-eyebrow",
                                                span { "最近使用" }
                                            }
                                            h1 { "{d.name}" }
                                            div { class: "p-hero-status",
                                                span { class: if !error.is_empty() { "p-dot warning" } else { "p-dot online" } }
                                                span {
                                                    if !error.is_empty() {
                                                        "连接异常 · 可重试"
                                                    } else if connecting {
                                                        "正在建立加密连接"
                                                    } else {
                                                        "在线 · 已配对"
                                                    }
                                                }
                                            }
                                            if connecting {
                                                p { class: "p-connect-status",
                                                    if streaming_ready {
                                                        "串流已连接，可在「设置」中调整画质并应用重连"
                                                    } else {
                                                        "正在通过加密通道启动 PiuLink 串流，可随时取消"
                                                    }
                                                }
                                            }
                                            div { class: "p-connect-row",
                                                button {
                                                    r#type: "button",
                                                    id: "p-connect-main",
                                                    class: "p-btn p-primary p-connect-button pl-interactive",
                                                    disabled: busy,
                                                    title: String::from(if busy { "当前有连接或操作正在进行" } else { "开始桌面串流" }),
                                                    onclick: move |_| {
                                                        start_stream(state, target.clone(), "Desktop".to_string(), None, None);
                                                    },
                                                    Icon {
                                                        kind: if connecting {
                                                            IconKind::LoaderCircle
                                                        } else if !error.is_empty() {
                                                            IconKind::RotateCw
                                                        } else {
                                                            IconKind::ArrowUpRight
                                                        },
                                                        size: 17,
                                                        class: if connecting { "p-spinner".to_string() } else { String::new() },
                                                    }
                                                    span { "{connect_label}" }
                                                }
                                                if connecting || busy {
                                                    button {
                                                        r#type: "button",
                                                        class: "p-btn p-ghost p-cancel",
                                                        onclick: move |_| {
                                                            state.write().cancel_active_work();
                                                            announce(state, if streaming_ready { "正在断开当前串流" } else { "已取消当前操作" });
                                                        },
                                                        if streaming_ready { "断开串流" } else { "取消" }
                                                    }
                                                }
                                            }
                                            div {
                                                class: if connecting { "p-progress is-active" } else { "p-progress" },
                                                role: "progressbar",
                                                "aria-valuemin": "0",
                                                "aria-valuemax": "100",
                                                "aria-valuenow": "{progress_pct}",
                                                span { style: "{progress_style}" }
                                            }
                                            if !error.is_empty() {
                                                {
                                                    let err_for_upload = error.clone();
                                                    rsx! {
                                                        div { class: "p-banner p-error", role: "alert",
                                                            Icon { kind: IconKind::CircleAlert, size: 16 }
                                                            span { "{error}" }
                                                            if let Some(pid) = d.id.as_deref().and_then(|v| v.parse::<Uuid>().ok()) {
                                                                button {
                                                                    r#type: "button",
                                                                    class: "p-text-button",
                                                                    onclick: move |_| {
                                                                        if let Ok(entries) = routes::connection_history(Some(pid)) {
                                                                            let mut st = state.write();
                                                                            st.history_entries = entries;
                                                                            st.navigate_to_modal(ModalKind::HistoryRoutes {
                                                                                profile_filter: Some(pid),
                                                                                retry_reason: None,
                                                                            });
                                                                        }
                                                                    },
                                                                    "历史线路"
                                                                }
                                                            }
                                                            button {
                                                                r#type: "button",
                                                                class: "p-text-button",
                                                                onclick: move |_| open_diagnostics_upload(state, err_for_upload.clone()),
                                                                Icon { kind: IconKind::Upload, size: 13 }
                                                                span { "上传日志" }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        DeviceArt {}
                                    }
                                }
                            }
                        }
                    } else {
                        div { class: "p-empty",
                            DeviceArt {}
                            span { class: "p-eyebrow", "控制端 · 从这里开始" }
                            h1 { "连接第一台电脑" }
                            p { class: "p-note", "输入 IP 或邀请链接、导入二维码图片，或扫描局域网中的 PiuLink 主机。" }
                            div { class: "p-inline-actions", style: "justify-content: center; margin-top: 4px;",
                                button {
                                    r#type: "button",
                                    class: "p-btn p-primary",
                                    onclick: move |_| {
                                        let mut st = state.write();
                                        st.new_addr_error.clear();
                                        st.navigate_to_modal(ModalKind::NewConnection);
                                    },
                                    Icon { kind: IconKind::Plus, size: 16 }
                                    span { "新建连接" }
                                }
                                button {
                                    r#type: "button",
                                    class: "p-btn p-secondary",
                                    onclick: move |_| {
                                        let mut st = state.write();
                                        st.discovered.clear();
                                        st.navigate_to_modal(ModalKind::Discovered);
                                        drop(st);
                                        spawn_action(state, Action::Discover, "正在搜索附近电脑…");
                                    },
                                    Icon { kind: IconKind::Radar, size: 16 }
                                    span { "发现附近电脑" }
                                }
                            }
                        }
                    }

                    HomeHostCard { state }
                }

                if !others.is_empty() {
                    section { class: "p-devices-section",
                        div { class: "p-section-head", "其他设备" }
                        div { class: "{others_grid_class}",
                            for item in others {
                                DeviceRow {
                                    state,
                                    target: item.target().to_owned(),
                                    name: item.name.clone(),
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn HomeHostCard(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let exe_path = s.exe_path.clone();
    let host = s.local_host.clone();
    let busy = s.local_host_busy;
    let err = s.local_host_error.clone();
    let copied = s.invite_copied;
    let public_rev = s.public_toggle_rev;
    drop(s);

    let exe_toggle = exe_path.clone();
    let exe_rotate = exe_path.clone();
    let exe_approve = exe_path.clone();
    let exe_reject = exe_path;
    let invite_on = host.enabled || host.link.is_some();
    let link_text = host.link.as_ref().map(|l| (**l).clone());
    let inline_qr_svg = link_text.as_deref().and_then(|l| qr_svg_markup_sized(l, 128));
    let header_sub = if !host.installed {
        "未检测到本机被控组件。"
    } else if host.link.is_some() {
        "邀请已开启，可随时查看或刷新。"
    } else if host.enabled {
        "正在生成二维码与邀请链接…"
    } else {
        "开启邀请，分享二维码或链接。"
    };

    rsx! {
        aside { class: "p-host-home-card", "aria-label": "接收连接",
            div {
                div { class: "p-host-home-head",
                    h2 { "接收连接" }
                    small { class: "p-host-sub", "{header_sub}" }
                }

                if let (Some(aid), Some(alabel)) = (host.approval_id, host.approval_label.clone()) {
                    div { class: "p-banner", style: "margin: 10px 0 0;",
                        Icon { kind: IconKind::Shield, size: 16 }
                        span { strong { "连接请求：{alabel}" } }
                        button {
                            r#type: "button",
                            class: "p-btn p-ghost",
                            disabled: busy,
                            title: String::from(if busy { "当前有其他操作正在进行" } else { "拒绝此设备连接本机" }),
                            onclick: move |_| {
                                state.write().local_host_busy = true;
                                let exe = exe_reject.clone();
                                let tx = state.read().tx.clone();
                                std::thread::spawn(move || {
                                    let stop = AtomicBool::new(false);
                                    let result = settings::reject_local_request(&exe, aid, &stop);
                                    let _ = tx.send(UiEvent::LocalInviteUpdated {
                                        result,
                                        notice: "已拒绝该设备连接本机",
                                    });
                                });
                            },
                            "拒绝"
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-primary",
                            disabled: busy,
                            title: String::from(if busy { "当前有其他操作正在进行" } else { "仅允许此设备本次连接本机" }),
                            onclick: move |_| {
                                state.write().local_host_busy = true;
                                let exe = exe_approve.clone();
                                let tx = state.read().tx.clone();
                                std::thread::spawn(move || {
                                    let stop = AtomicBool::new(false);
                                    let result = settings::approve_local_request(&exe, aid, &stop);
                                    let _ = tx.send(UiEvent::LocalInviteUpdated {
                                        result,
                                        notice: "已允许该设备本次连接",
                                    });
                                });
                            },
                            "允许本次"
                        }
                    }
                }

                if !err.is_empty() {
                    p { class: "p-form-error", style: "margin-top: 8px;", "{err}" }
                }

                div { class: "p-host-toggle-row",
                    strong { "开启邀请" }
                    for _k in [format!("home-inv-{}-{}-{}", host.enabled, busy, public_rev)] {
                        {
                            let exe_t = exe_toggle.clone();
                            rsx! {
                                input {
                                    key: "{_k}",
                                    class: "p-switch",
                                    r#type: "checkbox",
                                    "aria-label": "开启邀请",
                                    disabled: busy || !host.installed,
                                    title: String::from(if !host.installed { "请先安装本机 Host 服务" } else if busy { "当前有其他操作正在进行" } else { "切换远程邀请开关" }),
                                    checked: host.enabled,
                                    onchange: move |e| {
                                        let turn_on = e.checked();
                                        if turn_on && !host.has_password {
                                            prompt_set_host_password_first(state, false);
                                            return;
                                        }
                                        if turn_on && !host.ready {
                                            if let Some(host_exe) = host_executable(&exe_t).filter(|p| p.is_file()) {
                                                let mut cmd = std::process::Command::new(&host_exe);
                                                if let Some(parent) = host_exe.parent() {
                                                    cmd.current_dir(parent);
                                                }
                                                let _ = cmd.arg("--silent").spawn();
                                            }
                                        }
                                        {
                                            let mut st = state.write();
                                            st.local_host_busy = true;
                                            st.invite_copied = false;
                                        }
                                        let exe = exe_t.clone();
                                        let tx = state.read().tx.clone();
                                        std::thread::spawn(move || {
                                            let stop = AtomicBool::new(false);
                                            let (result, notice) = if turn_on {
                                                (settings::enable_local_invite(&exe, &stop), "已开启并生成邀请二维码")
                                            } else {
                                                (settings::disable_local_invite(&exe, &stop), "已关闭本机邀请链接")
                                            };
                                            let _ = tx.send(UiEvent::LocalInviteUpdated { result, notice });
                                        });
                                    },
                                }
                            }
                        }
                    }
                }
                if invite_on {
                    div { class: "p-invite-inline",
                        if let Some(svg) = inline_qr_svg.as_ref() {
                            div { class: "p-qr-inline-frame", dangerous_inner_html: "{svg}" }
                        } else {
                            div { class: "p-qr-inline-wait",
                                Icon { kind: IconKind::LoaderCircle, size: 22, class: "p-spinner" }
                                span { "正在生成二维码…" }
                            }
                        }
                        if let Some(link) = link_text.clone() {
                            div { class: "p-invite-inline-actions",
                                button {
                                    r#type: "button",
                                    class: "p-btn p-primary p-compact-pill",
                                    onclick: move |_| {
                                        if copy_text(&link) {
                                            state.write().invite_copied = true;
                                            announce(state, "已复制本机邀请链接");
                                        }
                                    },
                                    Icon { kind: if copied { IconKind::CircleCheck } else { IconKind::Copy }, size: 14 }
                                    span { if copied { "已复制" } else { "复制邀请链接" } }
                                }
                                button {
                                    r#type: "button",
                                    class: "p-icon-button p-qr-refresh-btn",
                                    title: "刷新二维码",
                                    "aria-label": "刷新二维码",
                                    disabled: busy || !host.ready,
                                    onclick: move |_| {
                                        if !host.has_password {
                                            prompt_set_host_password_first(state, false);
                                            return;
                                        }
                                        state.write().local_host_busy = true;
                                        state.write().invite_copied = false;
                                        let exe = exe_rotate.clone();
                                        let tx = state.read().tx.clone();
                                        std::thread::spawn(move || {
                                            let stop = AtomicBool::new(false);
                                            let result = settings::rotate_local_invite(&exe, &stop);
                                            let _ = tx.send(UiEvent::LocalInviteUpdated {
                                                result,
                                                notice: "已更换全新二维码与邀请链接",
                                            });
                                        });
                                    },
                                    Icon { kind: IconKind::RefreshCw, size: 14 }
                                }
                            }
                        }
                    }
                    div { class: "p-invite-view-wrap",
                        button {
                            r#type: "button",
                            class: "p-invite-view-pill",
                            onclick: move |_| {
                                let mut st = state.write();
                                st.invite_copied = false;
                                st.navigate_to_modal(ModalKind::HostInviteQr);
                            },
                            Icon { kind: IconKind::QrCode, size: 15 }
                            span { "查看邀请" }
                        }
                    }
                }
            }

            div { class: "p-host-footer-rows",
                button {
                    r#type: "button",
                    class: "p-host-row-btn",
                    "data-act": "home-host-cockpit",
                    onclick: move |_| {
                        {
                            let mut st = state.write();
                            st.set_settings_scope(SettingsScope::Host);
                            st.host_tab = HostSettingsTab::Security;
                            st.auth_devices_error.clear();
                            st.host_pwd_error.clear();
                            st.host_port_error.clear();
                            st.navigate_to_modal(ModalKind::Settings);
                        }
                        spawn_load_authorized_devices(state);
                        spawn_load_host_languages(state);
                    },
                    Icon { kind: IconKind::Shield, size: 16 }
                    span { "本机被控中心" }
                    Icon { kind: IconKind::ChevronRight, size: 15 }
                }
            }
        }
    }
}

#[component]
fn HomeFooterBar(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let status_text = if s.connecting && !s.connection_text.is_empty() {
        s.connection_text.clone()
    } else if !s.error.is_empty() {
        format!("连接异常：{}", s.error)
    } else if s.local_host.ready {
        format!(
            "客户端与被控端已就绪 · 默认端口 {}",
            crate::devices::DEFAULT_PORT
        )
    } else {
        format!(
            "客户端与被控端一体化工作台 · 默认端口 {}",
            crate::devices::DEFAULT_PORT
        )
    };
    drop(s);
    rsx! {
        footer { class: "p-footer-bar",
            div { class: "p-footer-status",
                span { class: "p-dot online" }
                span { "{status_text}" }
            }
            div { class: "p-community-strip",
                button {
                    r#type: "button",
                    class: "p-community-pill",
                    onclick: move |_| open_external_url(URL_GITHUB_REPO),
                    Icon { kind: IconKind::Github, size: 14 }
                    span { "GitHub 开源" }
                }
                button {
                    r#type: "button",
                    class: "p-community-pill",
                    onclick: move |_| open_external_url(URL_QQ_GROUP),
                    Icon { kind: IconKind::MessageCircle, size: 14 }
                    span { "BUG 反馈群" }
                }
                button {
                    r#type: "button",
                    class: "p-community-pill is-accent",
                    onclick: move |_| {
                        let mut st = state.write();
                        st.menu_open = false;
                        st.navigate_to_modal(ModalKind::About);
                    },
                    Icon { kind: IconKind::Sparkles, size: 14 }
                    span { "博客与社媒" }
                }
                button {
                    r#type: "button",
                    class: "p-community-pill",
                    title: "查看脱敏诊断摘要并上传日志反馈",
                    onclick: move |_| {
                        let tx = {
                            let mut st = state.write();
                            st.menu_open = false;
                            st.settings_scope = SettingsScope::Client;
                            st.settings_tab = SettingsTab::Diagnostics;
                            st.diag_confirm_open = false;
                            st.diag_result.clear();
                            st.logs_loading = true;
                            st.navigate_to_modal(ModalKind::Settings);
                            st.tx.clone()
                        };
                        std::thread::spawn(move || {
                            let _ = tx.send(UiEvent::LogsLoaded(settings::load_logs()));
                        });
                    },
                    Icon { kind: IconKind::Upload, size: 14 }
                    span { "上传日志反馈" }
                }
                button {
                    r#type: "button",
                    class: "p-community-pill p-skill-export-btn",
                    title: "导出便携式 AI 诊断 Skill 包 (piulink-diagnose-skill.zip)",
                    onclick: move |_| trigger_export_skill(state),
                    Icon { kind: IconKind::ArrowDownToLine, size: 14 }
                    span { "导出诊断 Skill" }
                }
            }
        }
    }
}

#[component]
fn DeviceRow(
    mut state: Signal<MatteUiState>,
    target: String,
    name: String,
) -> Element {
    let target_sel = target.clone();
    let target_menu = target;
    let dev_name = name.clone();
    rsx! {
        div { class: "p-device-card pl-interactive",
            button {
                r#type: "button",
                class: "p-device-main",
                oncontextmenu: move |e| {
                    e.prevent_default();
                    let coords = e.data().client_coordinates();
                    open_device_menu(state, target_menu.clone(), coords.x, coords.y);
                },
                onclick: move |_| {
                    {
                        let mut st = state.write();
                        st.selected_id = target_sel.clone();
                        st.error.clear();
                        st.sync_draft_from_selected();
                    }
                    let dev_name_r = dev_name.clone();
                    spawn_background_receiver(state, target_sel.clone(), dev_name_r);
                },
                Icon { kind: IconKind::Monitor, size: 18 }
                span { class: "p-device-name", "{name}" }
                Icon { kind: IconKind::ChevronRight, size: 15, class: "p-device-chevron" }
            }
        }
    }
}

fn open_device_menu(mut state: Signal<MatteUiState>, target: String, click_x: f64, click_y: f64) {
    let mut st = state.write();
    if st.menu_open && st.selected_id == target {
        st.menu_open = false;
        return;
    }
    st.selected_id = target;
    st.sync_draft_from_selected();
    st.menu_pos = (
        (click_x - 200.0).max(16.0),
        (click_y + 10.0).clamp(56.0, 420.0),
    );
    st.menu_open = true;
}

#[component]
fn ContextMenu(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let dev = s.selected_device().cloned();
    let (mx, my) = s.menu_pos;
    let menu_style = format!("left: {mx:.0}px; top: {my:.0}px; right: auto;");
    drop(s);
    let Some(dev) = dev else {
        return rsx! {};
    };
    let target = dev.target().to_owned();
    let t_apps = target.clone();
    let t_disp = target.clone();
    let t_wake = target.clone();
    let dev_id_opt = dev.id.clone();
    let dev_id_ssh = dev.id.clone();
    let edit_name = dev.name.clone();
    let edit_addr = dev.address.clone();
    let ssh_addr = dev.address.clone();
    let ssh_target = target.clone();

    rsx! {
        div {
            id: "p-context",
            class: "is-open pl-popover",
            style: "{menu_style}",
            role: "menu",
            "aria-label": "设备操作",
            onclick: move |e| e.stop_propagation(),
            button {
                r#type: "button",
                role: "menuitem",
                class: "p-menu-item",
                onclick: move |_| {
                    let mut st = state.write();
                    st.menu_open = false;
                    if !st.busy {
                        st.app_filter = AppFilter::All;
                        st.app_search.clear();
                    }
                    drop(st);
                    spawn_action(state, Action::Apps(t_apps.clone()), "正在读取远端应用…");
                },
                Icon { kind: IconKind::LayoutGrid, size: 16 }
                span { "打开应用列表" }
            }
            button {
                r#type: "button",
                role: "menuitem",
                class: "p-menu-item",
                onclick: move |_| {
                    let mut st = state.write();
                    st.menu_open = false;
                    st.edit_name_input = edit_name.clone();
                    st.edit_addr_input = edit_addr.clone();
                    st.edit_error.clear();
                    st.navigate_to_modal(ModalKind::EditDevice);
                },
                Icon { kind: IconKind::Pencil, size: 16 }
                span { "编辑名称与地址" }
            }
            if dev_id_opt.is_some() {
                button {
                    r#type: "button",
                    role: "menuitem",
                    class: "p-menu-item",
                    onclick: move |_| {
                        let mut st = state.write();
                        st.menu_open = false;
                        st.edit_unlock_input.zeroize();
                        st.edit_error.clear();
                        st.navigate_to_modal(ModalKind::UnlockCredential);
                    },
                    Icon { kind: IconKind::KeyRound, size: 16 }
                    span {
                        if dev.has_unlock_credential {
                            "锁屏自动解锁密码（已保存）"
                        } else {
                            "锁屏自动解锁密码"
                        }
                    }
                }
            }
            button {
                r#type: "button",
                role: "menuitem",
                class: "p-menu-item",
                onclick: move |_| {
                    let mut st = state.write();
                    st.menu_open = false;
                    drop(st);
                    spawn_action(state, Action::Displays(t_disp.clone()), "正在读取显示器列表…");
                },
                Icon { kind: IconKind::Monitor, size: 16 }
                span { "显示器列表" }
            }
            if let Some(pid) = dev_id_opt.clone() {
                button {
                    r#type: "button",
                    role: "menuitem",
                    class: "p-menu-item",
                    onclick: move |_| {
                        state.write().menu_open = false;
                        match routes::list(&pid) {
                            Ok((list, fixed)) => {
                                let mut st = state.write();
                                st.device_routes = list;
                                st.device_routes_fixed = fixed;
                                st.route_add_addr.clear();
                                st.route_add_label.clear();
                                st.route_rename_id = None;
                                st.navigate_to_modal(ModalKind::DeviceRoutes);
                            }
                            Err(err) => announce(state, err),
                        }
                    },
                    Icon { kind: IconKind::History, size: 16 }
                    span { "连接线路管理" }
                }
            }
            button {
                r#type: "button",
                role: "menuitem",
                class: "p-menu-item",
                onclick: move |_| {
                    let mut st = state.write();
                    st.menu_open = false;
                    st.navigate_to_modal(ModalKind::Transfer);
                },
                Icon { kind: IconKind::Send, size: 16 }
                span { "发送文件" }
            }
            button {
                r#type: "button",
                role: "menuitem",
                class: "p-menu-item",
                onclick: move |_| {
                    let mut st = state.write();
                    st.menu_open = false;
                    if !st.open_ssh_device(&ssh_target) {
                        return;
                    }
                    let host_fallback = crate::devices::Endpoint::parse_persisted(&ssh_addr)
                        .map(|endpoint| endpoint.host)
                        .unwrap_or_default();
                    if let Some(uid) = dev_id_ssh.as_deref().and_then(|v| Uuid::parse_str(v).ok()) {
                        if let Ok(Some(prof)) = ssh_store().and_then(|store| store.profile(uid)) {
                            st.ssh_host = prof.host().to_string();
                            st.ssh_port = prof.port().to_string();
                            st.ssh_user = prof.user().to_string();
                        } else {
                            st.ssh_host = host_fallback;
                            st.ssh_port = "22".to_string();
                            st.ssh_user = std::env::var("USERNAME").unwrap_or_default();
                        }
                    } else {
                        st.ssh_host = host_fallback;
                        st.ssh_port = "22".to_string();
                        st.ssh_user = std::env::var("USERNAME").unwrap_or_default();
                    }
                },
                Icon { kind: IconKind::Terminal, size: 16 }
                span { "SSH 终端" }
            }
            button {
                r#type: "button",
                role: "menuitem",
                class: "p-menu-item",
                onclick: move |_| {
                    state.write().menu_open = false;
                    spawn_action(state, Action::Wake(t_wake.clone()), "正在发送网络唤醒…");
                },
                Icon { kind: IconKind::Power, size: 16 }
                span { "网络唤醒" }
            }
            div { class: "p-menu-divider" }
            button {
                r#type: "button",
                role: "menuitem",
                class: "p-menu-item p-danger",
                onclick: move |_| {
                    let mut st = state.write();
                    st.menu_open = false;
                    st.navigate_to_modal(ModalKind::RemoveDeviceConfirm);
                },
                Icon { kind: IconKind::Trash2, size: 16 }
                span { "移除设备" }
            }
        }
    }
}

fn ssh_store() -> Result<SshStore, ssh::Error> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or(ssh::Error::Storage)?;
    let dir = PathBuf::from(local).join("ATIPiu Labs").join("PiuLink Client");
    Ok(SshStore::new(&dir))
}

#[component]
fn ModalOverlay(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let modal = s.modal.clone();
    let view_gen = s.view_transition_gen;
    let modal_motion = s.active_modal_motion_class();
    let nav_dir_attr = match s.nav_dir {
        NavDirection::Forward => "forward",
        NavDirection::Back => "back",
    };
    let dev_name = s
        .selected_device()
        .map(|d| d.name.clone())
        .unwrap_or_else(|| "电脑".to_string());
    let wide_modal = matches!(
        modal,
        ModalKind::About
        | ModalKind::Ssh
        | ModalKind::Apps
        | ModalKind::DeviceRoutes
    );
    let qr_modal = matches!(modal, ModalKind::HostInviteQr);
    let size_class = if qr_modal {
        "p-modal-qr"
    } else if wide_modal {
        "p-modal-wide"
    } else {
        ""
    };
    let modal_class = if size_class.is_empty() {
        modal_motion.to_string()
    } else if modal_motion.is_empty() {
        size_class.to_string()
    } else {
        format!("{size_class} {modal_motion}")
    };
    let title = match &modal {
        ModalKind::NewConnection => "新连接".to_string(),
        ModalKind::Discovered => "发现附近的电脑".to_string(),
        ModalKind::HistoryRoutes { retry_reason: Some(_), .. } => "选择历史线路重试".to_string(),
        ModalKind::HistoryRoutes { .. } => "连接历史路线".to_string(),
        ModalKind::DeviceRoutes => format!("{dev_name} · 连接线路"),
        ModalKind::EditDevice => "编辑名称与地址".to_string(),
        ModalKind::UnlockCredential => format!("{dev_name} · 锁屏自动解锁"),
        ModalKind::AuthPrompt => "连接授权".to_string(),
        ModalKind::Apps => {
            let apps_dev_name = s
                .apps_modal_device()
                .map(|d| d.name.clone())
                .unwrap_or_else(|| dev_name.clone());
            format!("{apps_dev_name} · 应用工作台")
        }
        ModalKind::Displays => format!("{dev_name} · 显示器"),
        ModalKind::Ssh => format!("{dev_name} · SSH 终端"),
        ModalKind::Transfer => format!("文件传输 · {dev_name}"),
        ModalKind::HostPassword => "修改访问密码".to_string(),
        ModalKind::About => "关于 PiuLink · 开源与交流".to_string(),
        ModalKind::RemoveDeviceConfirm => "移除设备？".to_string(),
        ModalKind::HostInviteQr => "邀请连接".to_string(),
        ModalKind::Settings | ModalKind::None => String::new(),
    };
    drop(s);

    rsx! {
        div {
            id: "p-overlay",
            class: "is-open pl-modal-backdrop",
            onclick: move |_| {
                let current_modal = state.read().modal.clone();
                if current_modal == ModalKind::AuthPrompt {
                    send_prompt_decision(state, "cancel", None);
                    return;
                }
                let was_settings = current_modal == ModalKind::Settings;
                {
                    let mut st = state.write();
                    if matches!(
                        st.modal,
                        ModalKind::Settings
                            | ModalKind::HostPassword
                            | ModalKind::UnlockCredential
                    ) {
                        clear_host_passwords(&mut st);
                    }
                    st.navigate_back_home();
                }
                if was_settings {
                    persist_draft_settings(state);
                }
            },
            section {
                key: "modal-{view_gen}",
                id: "p-modal",
                class: "{modal_class}",
                "data-nav-dir": "{nav_dir_attr}",
                role: "dialog",
                "aria-modal": "true",
                "aria-label": "{title}",
                onclick: move |e| e.stop_propagation(),
                div { id: "p-modal-content",
                    div { class: "p-modal-head",
                        h2 { "{title}" }
                        button {
                            r#type: "button",
                            class: "p-icon-button",
                            "aria-label": "关闭面板",
                            onclick: move |_| {
                                let current_modal = state.read().modal.clone();
                                if current_modal == ModalKind::AuthPrompt {
                                    send_prompt_decision(state, "cancel", None);
                                    return;
                                }
                                let was_settings = current_modal == ModalKind::Settings;
                                {
                                    let mut st = state.write();
                                    if matches!(
                                        st.modal,
                                        ModalKind::Settings
                                            | ModalKind::HostPassword
                                            | ModalKind::UnlockCredential
                                    ) {
                                        clear_host_passwords(&mut st);
                                    }
                                    st.navigate_back_home();
                                }
                                if was_settings {
                                    persist_draft_settings(state);
                                }
                            },
                            Icon { kind: IconKind::X, size: 16 }
                        }
                    }
                    ModalBody { state, modal }
                }
            }
        }
    }
}

#[component]
fn HostApprovalModal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let Some(aid) = s.local_host.approval_id else {
        return rsx! {};
    };
    let alabel = s
        .local_host
        .approval_label
        .clone()
        .unwrap_or_else(|| "未知设备".to_string());
    let busy = s.local_host_busy;
    let err = s.local_host_error.clone();
    let exe_approve = s.exe_path.clone();
    let exe_reject = s.exe_path.clone();
    drop(s);

    rsx! {
        div {
            id: "p-overlay",
            class: "is-open pl-modal-backdrop",
            style: "z-index: 1200;",
            section {
                id: "p-modal",
                class: "pl-modal-enter",
                role: "dialog",
                "aria-modal": "true",
                "aria-label": "本机连接审批",
                onclick: move |e| e.stop_propagation(),
                div { id: "p-modal-content",
                    div { class: "p-modal-head",
                        h2 { "本机连接审批" }
                    }
                    div { class: "p-stack", style: "gap: 12px;",
                        div { class: "p-banner",
                            Icon { kind: IconKind::Shield, size: 18 }
                            span {
                                strong { "设备「{alabel}」请求连接本机" }
                            }
                        }
                        p { class: "p-muted",
                            "点击「允许本次」将仅放行这一次连接；如需永久信任该设备，请在设置中的「安全与已配对设备」手动开启。如果对方已输入正确访问密码或主动取消，本弹窗会自动关闭。"
                        }
                        if !err.is_empty() {
                            p { class: "p-form-error", "{err}" }
                        }
                        div { class: "p-modal-actions", style: "display: flex; justify-content: flex-end; gap: 10px; margin-top: 8px;",
                            button {
                                r#type: "button",
                                class: "p-btn p-ghost",
                                disabled: busy,
                                onclick: move |_| {
                                    state.write().local_host_busy = true;
                                    let exe = exe_reject.clone();
                                    let tx = state.read().tx.clone();
                                    std::thread::spawn(move || {
                                        let stop = AtomicBool::new(false);
                                        let result = settings::reject_local_request(&exe, aid, &stop);
                                        let _ = tx.send(UiEvent::LocalInviteUpdated {
                                            result,
                                            notice: "已拒绝该设备连接本机",
                                        });
                                    });
                                },
                                "拒绝"
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-primary",
                                disabled: busy,
                                onclick: move |_| {
                                    state.write().local_host_busy = true;
                                    let exe = exe_approve.clone();
                                    let tx = state.read().tx.clone();
                                    std::thread::spawn(move || {
                                        let stop = AtomicBool::new(false);
                                        let result = settings::approve_local_request(&exe, aid, &stop);
                                        let _ = tx.send(UiEvent::LocalInviteUpdated {
                                            result,
                                            notice: "已允许该设备本次连接",
                                        });
                                    });
                                },
                                "允许本次"
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn ModalBody(mut state: Signal<MatteUiState>, modal: ModalKind) -> Element {
    match modal {
        ModalKind::NewConnection => render_new_connection_modal(state),
        ModalKind::Discovered => render_discovered_modal(state),
        ModalKind::HistoryRoutes {
            profile_filter,
            retry_reason,
        } => render_history_routes_modal(state, profile_filter, retry_reason),
        ModalKind::DeviceRoutes => render_device_routes_modal(state),
        ModalKind::EditDevice => render_edit_device_modal(state),
        ModalKind::UnlockCredential => render_unlock_credential_modal(state),
        ModalKind::AuthPrompt => render_auth_prompt_modal(state),
        ModalKind::Apps => render_apps_modal(state),
        ModalKind::Displays => render_displays_modal(state),
        ModalKind::Ssh => render_ssh_modal(state),
        ModalKind::Transfer => render_transfer_modal(state),
        ModalKind::HostPassword => render_host_password_modal(state),
        ModalKind::About => render_about_modal(state),
        ModalKind::RemoveDeviceConfirm => render_remove_confirm_modal(state),
        ModalKind::HostInviteQr => render_host_invite_qr_modal(state),
        ModalKind::Settings | ModalKind::None => rsx! {},
    }
}

fn render_host_invite_qr_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let exe_path = s.exe_path.clone();
    let host = s.local_host.clone();
    let busy = s.local_host_busy;
    let err = s.local_host_error.clone();
    let copied = s.invite_copied;
    drop(s);

    let exe_rotate = exe_path;
    let machine_name = std::env::var("COMPUTERNAME")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(|v| format!("这台电脑 · {v}"))
        .unwrap_or_else(|| "这台电脑".to_string());
    let link_text = host.link.as_ref().map(|l| (**l).clone());
    let qr_svg = link_text.as_deref().and_then(|l| qr_svg_markup_sized(l, 180));

    rsx! {
        div { class: "p-modal-body",
            div { class: "p-qr-modal-stage",
                span { class: "p-qr-subtitle", "{machine_name}" }
                if let Some(svg) = qr_svg.as_ref() {
                    div { class: "p-qr-modal-frame", dangerous_inner_html: "{svg}" }
                } else if !host.has_password {
                    div { class: "p-qr-modal-wait",
                        Icon { kind: IconKind::Shield, size: 28 }
                        strong { "请先设置本机连接密码" }
                        small { "为保障本机安全，开启远程邀请与生成二维码前需先设置连接密码。" }
                        button {
                            r#type: "button",
                            class: "p-btn p-primary",
                            "data-act": "qr-goto-set-password",
                            style: "margin-top: 8px;",
                            onclick: move |_| {
                                let mut st = state.write();
                                st.host_pwd_error.clear();
                                st.set_settings_scope(SettingsScope::Host);
                                st.set_host_tab(HostSettingsTab::Security);
                                st.navigate_to_modal(ModalKind::Settings);
                            },
                            "前往设置连接密码"
                        }
                    }
                } else {
                    div { class: "p-qr-modal-wait",
                        Icon { kind: IconKind::LoaderCircle, size: 28, class: "p-spinner" }
                        small { "正在生成二维码与邀请链接…" }
                    }
                }
                if host.has_password {
                    span { class: "p-qr-caption", "扫描二维码，或复制链接" }
                }
                if let Some(link) = link_text {
                    div { class: "p-host-qr-actions",
                        button {
                            r#type: "button",
                            class: "p-btn p-primary",
                            onclick: move |_| {
                                if copy_text(&link) {
                                    state.write().invite_copied = true;
                                    announce(state, "已复制本机邀请链接");
                                }
                            },
                            Icon { kind: if copied { IconKind::CircleCheck } else { IconKind::Copy }, size: 15 }
                            span { if copied { "已复制" } else { "复制邀请链接" } }
                        }
                        div { class: "p-host-qr-secondary-row",
                            button {
                                r#type: "button",
                                class: "p-btn p-ghost",
                                disabled: busy || !host.ready,
                                title: String::from(if !host.ready { "本机 Host 服务未就绪" } else if busy { "当前有其他操作正在进行" } else { "生成新的邀请二维码与链接" }),
                                onclick: move |_| {
                                    if !host.has_password {
                                        prompt_set_host_password_first(state, false);
                                        return;
                                    }
                                    state.write().local_host_busy = true;
                                    state.write().invite_copied = false;
                                    let exe = exe_rotate.clone();
                                    let tx = state.read().tx.clone();
                                    std::thread::spawn(move || {
                                        let stop = AtomicBool::new(false);
                                        let result = settings::rotate_local_invite(&exe, &stop);
                                        let _ = tx.send(UiEvent::LocalInviteUpdated {
                                            result,
                                            notice: "已更换全新二维码与邀请链接",
                                        });
                                    });
                                },
                                Icon { kind: IconKind::RefreshCw, size: 14 }
                                span { "刷新二维码" }
                            }
                        }
                    }
                } else if host.has_password {
                    p { class: "p-note", style: "margin-top: 0; text-align: center;", "正在登记本机连接地址，请稍候…" }
                }
                if !err.is_empty() {
                    p { class: "p-form-error", "{err}" }
                }
                p { class: "p-qr-footer-note", "关闭邀请后，此链接失效。关闭此窗口不会停用当前邀请。" }
            }
        }
    }
}

fn derive_device_name(name_input: &str, addr: &str) -> String {
    let trimmed = name_input.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if addr.contains("://") {
        "受邀电脑".to_string()
    } else {
        crate::devices::Endpoint::parse_persisted(addr)
            .map(|endpoint| endpoint.host)
            .unwrap_or_else(|_| "新电脑".to_owned())
    }
}

fn combine_host_and_port(host: &str, port: &str) -> String {
    let host = host.trim();
    let port = port.trim();
    if port.is_empty() || host.contains("://") {
        return host.to_string();
    }
    if host.starts_with('[') {
        if host.contains("]:") {
            return host.to_string();
        }
        return format!("{host}:{port}");
    }
    if host.matches(':').count() == 1 {
        return host.to_string();
    }
    if host.contains(':') {
        return format!("[{host}]:{port}");
    }
    format!("{host}:{port}")
}

fn render_new_connection_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let tab = s.new_conn_tab;
    let tab_gen = s.tab_transition_gen;
    let invite_val = s.new_invite_input.clone();
    let name_val = s.new_name_input.clone();
    let addr_val = s.new_addr_input.clone();
    let port_val = s.new_manual_port.clone();
    let adv_open = s.new_advanced_open;
    let err = s.new_addr_error.clone();
    let busy = s.busy;
    let qr_busy = s.qr_import_busy;
    let status_text = s.connection_text.clone();
    drop(s);

    let can_submit = match tab {
        NewConnTab::Invite => !busy && !invite_val.trim().is_empty(),
        NewConnTab::Manual => !busy && !addr_val.trim().is_empty(),
    };

    rsx! {
        div { class: "p-modal-body",
            p { class: "p-note", style: "margin-top: 0;",
                if tab == NewConnTab::Invite {
                    "粘贴邀请链接，连接另一台电脑。"
                } else {
                    "输入设备地址，连接另一台电脑。"
                }
            }
            div { class: "p-segmented", role: "tablist", "aria-label": "连接方式",
                button {
                    r#type: "button",
                    role: "tab",
                    "aria-selected": tab == NewConnTab::Invite,
                    class: if tab == NewConnTab::Invite { "p-seg-btn is-active" } else { "p-seg-btn" },
                    onclick: move |_| {
                        let mut st = state.write();
                        st.set_new_conn_tab(NewConnTab::Invite);
                        st.new_addr_error.clear();
                    },
                    "邀请链接"
                }
                button {
                    r#type: "button",
                    role: "tab",
                    "aria-selected": tab == NewConnTab::Manual,
                    class: if tab == NewConnTab::Manual { "p-seg-btn is-active" } else { "p-seg-btn" },
                    onclick: move |_| {
                        let mut st = state.write();
                        st.set_new_conn_tab(NewConnTab::Manual);
                        st.new_addr_error.clear();
                    },
                    "手动地址"
                }
            }
            form {
                key: "new-conn-tab-{tab_gen}",
                id: "p-new-form",
                class: "pl-tab-panel",
                onsubmit: move |e| {
                    e.prevent_default();
                    let (cur_tab, name_raw, invite_raw, addr_raw, port_raw) = {
                        let st = state.read();
                        (
                            st.new_conn_tab,
                            st.new_name_input.clone(),
                            st.new_invite_input.trim().to_string(),
                            st.new_addr_input.trim().to_string(),
                            st.new_manual_port.trim().to_string(),
                        )
                    };
                    let combined = match cur_tab {
                        NewConnTab::Invite => invite_raw,
                        NewConnTab::Manual => combine_host_and_port(&addr_raw, &port_raw),
                    };
                    if combined.is_empty() || combined.contains(['\r', '\n']) {
                        state.write().new_addr_error = "请输入有效的 IP 地址、主机名或 PiuLink 邀请链接。".to_string();
                        return;
                    }
                    let final_name = derive_device_name(&name_raw, &combined);
                    let status_msg = if cur_tab == NewConnTab::Invite || combined.contains("://") {
                        "正在解析邀请并连接主机…"
                    } else {
                        "正在验证并连接主机…"
                    };
                    spawn_action(state, Action::Save(final_name, combined), status_msg);
                },
                if tab == NewConnTab::Invite {
                    div { class: "p-invite-box",
                        textarea {
                            id: "p-new-invite",
                            class: "p-field p-invite-textarea",
                            placeholder: "粘贴邀请链接",
                            value: "{invite_val}",
                            oninput: move |e| {
                                let mut st = state.write();
                                st.new_invite_input = e.value();
                                st.new_addr_error.clear();
                            },
                        }
                        button {
                            r#type: "button",
                            class: "p-icon-button p-invite-paste-btn",
                            title: "从剪贴板粘贴邀请链接",
                            "aria-label": "粘贴剪贴板内容",
                            onclick: move |_| {
                                if let Some(txt) = read_clipboard_text() {
                                    let trimmed = txt.trim().to_string();
                                    if !trimmed.is_empty() {
                                        let mut st = state.write();
                                        st.new_invite_input = trimmed;
                                        st.new_addr_error.clear();
                                        drop(st);
                                        announce(state, "已粘贴剪贴板内容");
                                        return;
                                    }
                                }
                                let tx = {
                                    let mut st = state.write();
                                    if st.qr_import_busy {
                                        return;
                                    }
                                    st.qr_import_busy = true;
                                    st.tx.clone()
                                };
                                std::thread::spawn(move || {
                                    let cancel = AtomicBool::new(false);
                                    let res = unsafe {
                                        qr_import::import_clipboard(std::ptr::null_mut(), &cancel)
                                    };
                                    let _ = tx.send(UiEvent::QrImported(res));
                                });
                            },
                            Icon { kind: IconKind::ClipboardPaste, size: 15 }
                        }
                    }
                    p { class: "p-note", "在另一台电脑上开启邀请，即可获取链接。" }
                    div { class: "p-divider-label", span { "或通过二维码导入" } }
                    button {
                        r#type: "button",
                        class: "p-list-item",
                        disabled: busy || qr_busy,
                        onclick: move |_| {
                            let tx = {
                                let mut st = state.write();
                                if st.qr_import_busy {
                                    return;
                                }
                                st.qr_import_busy = true;
                                st.tx.clone()
                            };
                            std::thread::spawn(move || {
                                let event = match unsafe { qr_import::pick_image(std::ptr::null_mut()) } {
                                    Ok(Some(path)) => {
                                        let cancel = AtomicBool::new(false);
                                        UiEvent::QrImported(qr_import::import_image(&path, &cancel))
                                    }
                                    Ok(None) => UiEvent::QrImported(Ok(qr_import::Import::Cancelled)),
                                    Err(err) => UiEvent::QrImported(Err(err)),
                                };
                                let _ = tx.send(event);
                            });
                        },
                        Icon {
                            kind: if qr_busy { IconKind::LoaderCircle } else { IconKind::ImagePlus },
                            size: 17,
                            class: if qr_busy { "p-spinner".to_string() } else { String::new() },
                        }
                        span {
                            strong { if qr_busy { "正在识别二维码…" } else { "导入二维码图片" } }
                            small { "从本地 PNG / JPEG / BMP 识别 PiuLink 邀请" }
                        }
                        Icon { kind: IconKind::ChevronRight, size: 16 }
                    }
                } else {
                    label { class: "p-form-field", style: "margin-top: 2px;", r#for: "p-new-addr", "设备地址" }
                    input {
                        id: "p-new-addr",
                        class: "p-field",
                        autocomplete: "off",
                        placeholder: "输入设备地址，例如 192.168.1.26",
                        value: "{addr_val}",
                        oninput: move |e| {
                            let mut st = state.write();
                            st.new_addr_input = e.value();
                            st.new_addr_error.clear();
                        },
                    }
                    label { class: "p-form-field", r#for: "p-new-port", "端口" }
                    input {
                        id: "p-new-port",
                        class: "p-field",
                        autocomplete: "off",
                        inputmode: "numeric",
                        placeholder: "按连接配置填写（默认 {crate::devices::DEFAULT_PORT}）",
                        value: "{port_val}",
                        oninput: move |e| {
                            let mut st = state.write();
                            st.new_manual_port = e.value();
                            st.new_addr_error.clear();
                        },
                    }
                    button {
                        r#type: "button",
                        class: "p-advanced-toggle",
                        onclick: move |_| {
                            let mut st = state.write();
                            st.new_advanced_open = !st.new_advanced_open;
                        },
                        Icon { kind: if adv_open { IconKind::ChevronDown } else { IconKind::ChevronRight }, size: 15 }
                        span { "高级选项" }
                    }
                    if adv_open {
                        label { class: "p-form-field", r#for: "p-new-name", "设备名称（可选）" }
                        input {
                            id: "p-new-name",
                            class: "p-field",
                            autocomplete: "off",
                            placeholder: "留空则自动根据地址命名",
                            value: "{name_val}",
                            oninput: move |e| {
                                state.write().new_name_input = e.value();
                            },
                        }
                        button {
                            r#type: "button",
                            class: "p-list-item",
                            disabled: busy,
                            title: String::from(if busy { "当前有其他操作正在进行" } else { "扫描同一局域网内正在运行的 PiuLink Host" }),
                            onclick: move |_| {
                                spawn_action(state, Action::Discover, "正在局域网发现电脑…");
                            },
                            Icon { kind: IconKind::Radar, size: 17 }
                            span {
                                strong { "发现附近的电脑" }
                                small { "扫描同一局域网内正在运行的 PiuLink Host" }
                            }
                            Icon { kind: IconKind::ChevronRight, size: 16 }
                        }
                        button {
                            r#type: "button",
                            class: "p-list-item",
                            disabled: busy,
                            title: String::from(if busy { "当前有其他操作正在进行" } else { "从已保存的局域网或邀请路线快速发起连接" }),
                            onclick: move |_| match routes::connection_history(None) {
                                Ok(entries) => {
                                    let mut st = state.write();
                                    st.history_entries = entries;
                                    st.modal = ModalKind::HistoryRoutes {
                                        profile_filter: None,
                                        retry_reason: None,
                                    };
                                }
                                Err(err) => {
                                    state.write().new_addr_error = err;
                                }
                            },
                            Icon { kind: IconKind::History, size: 17 }
                            span {
                                strong { "连接历史路线" }
                                small { "从已保存的局域网或邀请路线快速发起连接" }
                            }
                            Icon { kind: IconKind::ChevronRight, size: 16 }
                        }
                    }
                }
                if busy {
                    div { class: "p-auth-status-pill", role: "status", style: "margin-top: 10px;",
                        Icon { kind: IconKind::LoaderCircle, size: 16, class: "p-spinner" }
                        span {
                            if status_text.is_empty() {
                                "正在连接主机…"
                            } else {
                                "{status_text}"
                            }
                        }
                    }
                }
                if !err.is_empty() {
                    p { class: "p-form-error", role: "alert", "{err}" }
                }
            }
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-secondary",
                onclick: move |_| {
                    let mut st = state.write();
                    if st.busy {
                        if let Some(cancel) = st.active_cancel.take() {
                            cancel.store(true, Ordering::SeqCst);
                        }
                        st.busy = false;
                        st.connection_text.clear();
                    }
                    st.modal = ModalKind::None;
                },
                if busy { "取消连接" } else { "取消" }
            }
            button {
                r#type: "submit",
                form: "p-new-form",
                class: "p-btn p-primary",
                disabled: !can_submit,
                title: String::from(if busy { "正在连接，请稍候" } else if !can_submit { "请填写完整的设备名称和地址或邀请链接" } else { "" }),
                if busy {
                    Icon { kind: IconKind::LoaderCircle, size: 15, class: "p-spinner" }
                    span { "正在连接…" }
                } else if tab == NewConnTab::Invite {
                    "继续"
                } else {
                    "连接"
                }
            }
        }
    }
}

fn render_discovered_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let found = s.discovered.clone();
    let busy = s.busy;
    drop(s);

    rsx! {
        div { class: "p-modal-body",
            if found.is_empty() {
                div { class: "p-empty-state",
                    Icon { kind: IconKind::MonitorOff, size: 30 }
                    p { "未在当前局域网发现可用的 PiuLink Host" }
                    small { class: "p-note", "请确认目标电脑已启动 PiuLink Host 并处于同一子网。" }
                }
            } else {
                p { class: "p-note", "点击下方任意主机将其添加到设备列表：" }
                for dev in found {
                    {
                        let name = dev.name.clone();
                        let addr = dev.address.clone();
                        rsx! {
                            button {
                                r#type: "button",
                                class: "p-list-item",
                                disabled: busy,
                                onclick: move |_| {
                                    spawn_action(state, Action::Save(name.clone(), addr.clone()), "正在保存发现的电脑…");
                                },
                                Icon { kind: IconKind::Monitor, size: 17 }
                                span {
                                    strong { "{dev.name}" }
                                    small { "{dev.address}" }
                                }
                                Icon { kind: IconKind::ArrowRight, size: 16 }
                            }
                        }
                    }
                }
            }
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-ghost",
                onclick: move |_| { state.write().modal = ModalKind::NewConnection; },
                "返回"
            }
            button {
                r#type: "button",
                class: "p-btn p-secondary",
                disabled: busy,
                onclick: move |_| spawn_action(state, Action::Discover, "正在重新扫描…"),
                "重新扫描"
            }
        }
    }
}

fn render_history_routes_modal(
    mut state: Signal<MatteUiState>,
    profile_filter: Option<Uuid>,
    retry_reason: Option<String>,
) -> Element {
    let entries = state.read().history_entries.clone();
    let can_clear_auth = profile_filter.is_some()
        && retry_reason.as_deref().is_some_and(|reason| {
            reason.contains("另一台电脑")
                || reason.contains("设备授权")
                || reason.contains("配对证书")
                || reason.contains("主机身份")
                || reason.contains("原配对")
        });
    rsx! {
        div { class: "p-modal-body",
            if let Some(reason) = retry_reason {
                {
                    let reason_for_upload = reason.clone();
                    rsx! {
                        div { class: "p-banner p-error",
                            Icon { kind: IconKind::CircleAlert, size: 16 }
                            span { "{reason}" }
                            button {
                                r#type: "button",
                                class: "p-text-button",
                                onclick: move |_| open_diagnostics_upload(state, reason_for_upload.clone()),
                                Icon { kind: IconKind::Upload, size: 13 }
                                span { "上传日志" }
                            }
                        }
                    }
                }
            }
            if entries.is_empty() {
                div { class: "p-empty-state",
                    Icon { kind: IconKind::History, size: 28 }
                    p { "暂无历史连接线路" }
                    small { class: "p-note", "保存设备或成功连接后，可用路线会记录在这里。" }
                }
            } else {
                for entry in entries {
                    {
                        let pid = entry.profile_id.to_string();
                        let rid = entry.route.id;
                        let kind_label = match entry.route.kind {
                            RouteKind::Direct => "直连地址",
                            RouteKind::Invite => "PiuLink 邀请",
                        };
                        let addr_sub = entry
                            .route
                            .address
                            .as_deref()
                            .filter(|a| !a.contains("://"))
                            .unwrap_or("加密邀请路线");
                        let title = if entry.route.label.trim().is_empty() {
                            format!("{} · {kind_label}", entry.device_name)
                        } else {
                            format!("{} · {} ({kind_label})", entry.device_name, entry.route.label)
                        };
                        let active_mark = if entry.route.active { " · 默认" } else { "" };
                        rsx! {
                            button {
                                r#type: "button",
                                class: "p-list-item",
                                onclick: move |_| {
                                    state.write().selected_id = pid.clone();
                                    start_stream(state, pid.clone(), "Desktop".to_string(), None, Some(rid));
                                },
                                Icon { kind: IconKind::Link, size: 16 }
                                span {
                                    strong { "{title}{active_mark}" }
                                    small { "{addr_sub}" }
                                }
                                Icon { kind: IconKind::ArrowRight, size: 16 }
                            }
                        }
                    }
                }
            }
        }
        div { class: "p-modal-foot",
            if let (true, Some(pid)) = (can_clear_auth, profile_filter) {
                button {
                    r#type: "button",
                    class: "p-btn p-primary",
                    onclick: move |_| {
                        let cancel = AtomicBool::new(false);
                        match routes::clear_host_authorization(pid, &cancel) {
                            Ok(()) => {
                                {
                                    let mut st = state.write();
                                    clear_host_passwords(&mut st);
                                    st.modal = ModalKind::None;
                                    st.selected_id = pid.to_string();
                                }
                                start_stream(state, pid.to_string(), "Desktop".to_string(), None, None);
                            }
                            Err(err) => {
                                state.write().error = err;
                            }
                        }
                    },
                    "清除旧授权并重连"
                }
            }
            button {
                r#type: "button",
                class: "p-btn p-ghost",
                onclick: move |_| {
                    let mut st = state.write();
                    clear_host_passwords(&mut st);
                    st.modal = ModalKind::None;
                },
                "关闭"
            }
        }
    }
}

fn spawn_route_op(
    mut state: Signal<MatteUiState>,
    work: impl FnOnce(&AtomicBool) -> Result<RouteOpResult, String> + Send + 'static,
) {
    let (tx, serial, cancel) = {
        let mut s = state.write();
        if s.route_op_busy {
            return;
        }
        s.route_op_busy = true;
        s.route_op_serial = s.route_op_serial.wrapping_add(1);
        let cancel = Arc::new(AtomicBool::new(false));
        s.route_op_cancel = Some(cancel.clone());
        (s.tx.clone(), s.route_op_serial, cancel)
    };
    std::thread::spawn(move || {
        let result = work(&cancel);
        let _ = tx.send(UiEvent::RouteOpFinished { serial, result });
    });
}

fn render_device_routes_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let profile_id = s.selected_device().and_then(|d| d.id.clone()).unwrap_or_default();
    let list = s.device_routes.clone();
    let fixed = s.device_routes_fixed;
    let route_busy = s.route_op_busy;
    let add_addr = s.route_add_addr.clone();
    let add_label = s.route_add_label.clone();
    drop(s);

    let pid_mode = profile_id.clone();
    let pid_add = profile_id.clone();

    rsx! {
        div { class: "p-modal-body",
            div { class: "p-banner",
                span {
                    if fixed { "模式：固定当前默认线路" } else { "模式：自动选线（当前线路优先）" }
                }
                button {
                    r#type: "button",
                    class: "p-text-button",
                    disabled: route_busy,
                    onclick: move |_| {
                        let pid = pid_mode.clone();
                        let next_fixed = !fixed;
                        spawn_route_op(state, move |cancel| {
                            routes::set_fixed(&pid, next_fixed, cancel)?;
                            Ok(RouteOpResult::FixedChanged { fixed: next_fixed })
                        });
                    },
                    if fixed { "切换为自动选线" } else { "固定当前线路" }
                }
            }
            for route in list {
                {
                    let rid = route.id;
                    let pid_act = profile_id.clone();
                    let pid_del = profile_id.clone();
                    let kind = match route.kind {
                        RouteKind::Direct => "直连",
                        RouteKind::Invite => "邀请",
                    };
                    let desc = route
                        .address
                        .as_deref()
                        .filter(|a| !a.contains("://"))
                        .unwrap_or("PiuLink 邀请");
                    let label = if route.label.trim().is_empty() { kind.to_string() } else { route.label.clone() };
                    rsx! {
                        div { class: "p-setting-row",
                            span {
                                strong {
                                    "{label} · {kind}"
                                    if route.active {
                                        span { class: "p-badge", " 默认" }
                                    }
                                }
                                small { "{desc}" }
                            }
                            div { class: "p-inline-actions",
                                if !route.active {
                                    button {
                                        r#type: "button",
                                        class: "p-btn p-secondary",
                                        disabled: route_busy,
                                        onclick: move |_| {
                                            let pid = pid_act.clone();
                                            spawn_route_op(state, move |cancel| {
                                                routes::activate(&pid, rid, cancel)?;
                                                let (next, f) = routes::list(&pid)?;
                                                Ok(RouteOpResult::Activated { routes: next, fixed: f })
                                            });
                                        },
                                        if route_busy { "处理中…" } else { "设为主线" }
                                    }
                                    button {
                                        r#type: "button",
                                        class: "p-btn p-danger",
                                        disabled: route_busy,
                                        onclick: move |_| {
                                            let pid = pid_del.clone();
                                            spawn_route_op(state, move |cancel| {
                                                let next = routes::remove(&pid, rid, cancel)?;
                                                Ok(RouteOpResult::Removed { routes: next })
                                            });
                                        },
                                        "删除"
                                    }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "p-divider-label", span { "添加备用线路" } }
            label { class: "p-form-field", "地址或邀请链接" }
            input {
                class: "p-field",
                placeholder: "例如 192.168.1.26 或 https://.../piulink/join#...",
                value: "{add_addr}",
                oninput: move |e| { state.write().route_add_addr = e.value(); },
            }
            label { class: "p-form-field", "线路名称（可选）" }
            input {
                class: "p-field",
                placeholder: "例如 客厅 Wi-Fi",
                value: "{add_label}",
                oninput: move |e| { state.write().route_add_label = e.value(); },
            }
            button {
                r#type: "button",
                class: "p-btn p-primary p-wide",
                disabled: route_busy,
                onclick: move |_| {
                    let (addr, label) = {
                        let st = state.read();
                        (st.route_add_addr.trim().to_string(), st.route_add_label.trim().to_string())
                    };
                    if addr.is_empty() {
                        announce(state, "请输入线路地址或邀请链接");
                        return;
                    }
                    let pid = pid_add.clone();
                    spawn_route_op(state, move |cancel| {
                        let next = routes::add(&pid, &addr, &label, cancel)?;
                        Ok(RouteOpResult::Added { routes: next })
                    });
                },
                if route_busy { "处理中…" } else { "添加备用线路" }
            }
        }
    }
}

fn render_edit_device_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let target = s.selected_device().and_then(|d| d.id.clone()).unwrap_or_default();
    let name_val = s.edit_name_input.clone();
    let addr_val = s.edit_addr_input.clone();
    let err = s.edit_error.clone();
    let busy = s.busy;
    drop(s);

    rsx! {
        div { class: "p-modal-body",
            label { class: "p-form-field", "设备名称" }
            input {
                class: "p-field",
                value: "{name_val}",
                oninput: move |e| {
                    let mut st = state.write();
                    st.edit_name_input = e.value();
                    st.edit_error.clear();
                },
            }
            label { class: "p-form-field", "地址或连接目标" }
            input {
                class: "p-field",
                value: "{addr_val}",
                oninput: move |e| {
                    let mut st = state.write();
                    st.edit_addr_input = e.value();
                    st.edit_error.clear();
                },
            }
            if !err.is_empty() {
                p { class: "p-form-error", "{err}" }
            }
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-ghost",
                onclick: move |_| { state.write().navigate_back_home(); },
                "取消"
            }
            button {
                r#type: "button",
                class: "p-btn p-primary",
                disabled: busy || target.is_empty(),
                title: String::from(if target.is_empty() { "未选中设备" } else if busy { "当前有其他操作正在进行" } else { "保存修改" }),
                onclick: move |_| {
                    let (name, addr) = {
                        let st = state.read();
                        (st.edit_name_input.trim().to_string(), st.edit_addr_input.trim().to_string())
                    };
                    if name.is_empty() || addr.is_empty() {
                        state.write().edit_error = "请填写名称和地址。".to_string();
                        return;
                    }
                    spawn_action(state, Action::Edit(target.clone(), name, addr), "正在保存设备修改…");
                },
                "保存修改"
            }
        }
    }
}

fn render_unlock_credential_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let target = s.selected_device().and_then(|d| d.id.clone()).unwrap_or_default();
    let has_saved = s
        .selected_device()
        .is_some_and(|d| d.has_unlock_credential);
    let unlock_val = s.edit_unlock_input.clone();
    let err = s.edit_error.clone();
    let busy = s.busy;
    drop(s);
    let target_clear = target.clone();

    rsx! {
        div { class: "p-modal-body",
            p { class: "p-note", style: "margin-top: 0;",
                if has_saved {
                    "已为此设备在本机加密保存 Windows 锁屏 PIN 或登录密码。发起远控时若检测到电脑处于锁屏状态，将自动输入并回车解锁；电脑未锁屏时不会发送任何按键。"
                } else {
                    "保存此电脑的 Windows 锁屏 PIN 或登录密码后，远控遇到锁屏将自动唤醒并输入密码回车解锁。密码仅使用当前系统用户 DPAPI 加密存储在本地，不会上传到远端电脑。"
                }
            }
            label { class: "p-form-field", "Windows 锁屏 PIN 或密码" }
            input {
                r#type: "password",
                class: "p-field",
                placeholder: if has_saved { "输入新密码以更新（当前已保存）" } else { "输入 Windows 锁屏 PIN 或密码" },
                value: "{unlock_val}",
                oninput: move |e| {
                    let mut st = state.write();
                    st.edit_unlock_input = e.value();
                    st.edit_error.clear();
                },
            }
            if !err.is_empty() {
                p { class: "p-form-error", "{err}" }
            }
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-ghost",
                onclick: move |_| {
                    let mut st = state.write();
                    clear_host_passwords(&mut st);
                    st.modal = ModalKind::None;
                },
                "取消"
            }
            if has_saved {
                button {
                    r#type: "button",
                    class: "p-btn p-danger",
                    disabled: busy || target.is_empty(),
                    onclick: move |_| {
                        let mut st = state.write();
                        clear_host_passwords(&mut st);
                        drop(st);
                        spawn_action(
                            state,
                            Action::SetUnlockCredential {
                                id: target_clear.clone(),
                                credential: None,
                            },
                            "正在清除解锁密码…",
                        );
                    },
                    "清除密码"
                }
            }
            button {
                r#type: "button",
                class: "p-btn p-primary",
                disabled: busy || target.is_empty() || unlock_val.is_empty(),
                onclick: move |_| {
                    let cred = {
                        let mut st = state.write();
                        let val = Zeroizing::new(st.edit_unlock_input.clone());
                        clear_host_passwords(&mut st);
                        val
                    };
                    if cred.is_empty() {
                        state.write().edit_error = "请输入 Windows 锁屏 PIN 或密码。".to_string();
                        return;
                    }
                    spawn_action(
                        state,
                        Action::SetUnlockCredential {
                            id: target.clone(),
                            credential: Some(cred),
                        },
                        "正在保存解锁密码…",
                    );
                },
                "保存密码"
            }
        }
    }
}

fn send_prompt_decision(
    mut state: Signal<MatteUiState>,
    decision: &'static str,
    password: Option<Zeroizing<String>>,
) {
    let mut st = state.write();
    let keep_auth_open = decision == "password"
        && st
            .pending_prompt
            .as_ref()
            .is_some_and(|p| p.prompt.kind == "authorize");
    if keep_auth_open {
        if let Some(p) = st.pending_prompt.as_mut() {
            p.password_input.zeroize();
            if let Some(tx) = p.reply.take() {
                let _ = tx.send(Answer {
                    id: p.prompt.id,
                    decision,
                    password: password.map(|s| s.to_string()),
                    sequence: None,
                    text: None,
                    applied: false,
                });
            }
        }
        clear_host_passwords(&mut st);
        return;
    }
    let mut should_cancel_active = false;
    if let Some(mut p) = st.pending_prompt.take() {
        p.password_input.zeroize();
        if let Some(tx) = p.reply.take() {
            let _ = tx.send(Answer {
                id: p.prompt.id,
                decision,
                password: password.map(|s| s.to_string()),
                sequence: None,
                text: None,
                applied: false,
            });
        } else if decision == "cancel" {
            should_cancel_active = true;
        }
    }
    if should_cancel_active {
        if let Some(flag) = st.active_cancel.as_ref() {
            flag.store(true, Ordering::Release);
        }
    }
    clear_host_passwords(&mut st);
    st.modal = ModalKind::None;
}

fn render_auth_prompt_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let Some(pending) = s.pending_prompt.as_ref() else {
        return rsx! {};
    };
    let kind = pending.prompt.kind.clone();
    let host = pending.prompt.host.clone();
    let fp = pending.prompt.fingerprint.clone();
    let status = pending.prompt.status.clone();
    let pwd = pending.password_input.clone();
    let verifying = pending.reply.is_none();
    drop(s);

    if kind == "authorize" {
        let fp_short: String = fp.chars().take(24).collect();
        let pwd_error = if status.starts_with("PasswordRejected") {
            Some(prompt_status_text(&status))
        } else {
            None
        };
        let submit_disabled = verifying || pwd.is_empty();
        rsx! {
            div { class: "p-modal-body",
                div { class: "p-auth-card",
                    div { class: "p-auth-status-pill", role: "status",
                        Icon { kind: IconKind::LoaderCircle, size: 16, class: "p-spinner" }
                        span { "正在等待主机确认…" }
                    }
                    div { class: "p-auth-host-badge",
                        Icon { kind: IconKind::Shield, size: 18 }
                        span {
                            strong { "{host}" }
                            if !fp_short.is_empty() {
                                small { "指纹 {fp_short}…" }
                            }
                        }
                    }
                    div { class: "p-divider-label",
                        span { "或输入主机连接密码直接进入" }
                    }
                    div { class: "p-auth-pwd-row",
                        input {
                            id: "p-auth-pwd",
                            class: "p-field",
                            r#type: "password",
                            autocomplete: "off",
                            placeholder: "输入主机连接密码",
                            disabled: verifying,
                            value: "{pwd.as_str()}",
                            oninput: move |e| {
                                if let Some(p) = state.write().pending_prompt.as_mut() {
                                    p.password_input = Zeroizing::new(e.value());
                                }
                            },
                            onkeydown: move |e| {
                                if e.key() == Key::Enter {
                                    let p = state
                                        .read()
                                        .pending_prompt
                                        .as_ref()
                                        .filter(|x| x.reply.is_some() && !x.password_input.is_empty())
                                        .map(|x| x.password_input.clone());
                                    if let Some(pwd_val) = p {
                                        send_prompt_decision(state, "password", Some(pwd_val));
                                    }
                                }
                            },
                        }
                        if let Some(err_text) = pwd_error {
                            p { class: "p-form-error", role: "alert", style: "margin:0", "{err_text}" }
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-primary p-wide",
                            disabled: submit_disabled,
                            onclick: move |_| {
                                let p = state
                                    .read()
                                    .pending_prompt
                                    .as_ref()
                                    .map(|x| x.password_input.clone())
                                    .unwrap_or_default();
                                send_prompt_decision(state, "password", Some(p));
                            },
                            if verifying { "正在验证密码…" } else { "使用密码直接进入" }
                        }
                    }
                }
            }
            div { class: "p-modal-foot",
                button {
                    r#type: "button",
                    class: "p-btn p-ghost",
                    onclick: move |_| send_prompt_decision(state, "cancel", None),
                    "取消连接"
                }
            }
        }
    } else if kind == "compare" {
        let prefix: String = fp.chars().take(16).collect();
        rsx! {
            div { class: "p-modal-body",
                p { "请在对方电脑的「允许连接本机」中核对主机标识是否一致：" }
                div { class: "p-banner",
                    Icon { kind: IconKind::Shield, size: 17 }
                    span {
                        strong { "{host}" }
                        small { " · 标识 {prefix}" }
                    }
                }
            }
            div { class: "p-modal-foot",
                button {
                    r#type: "button",
                    class: "p-btn p-ghost",
                    onclick: move |_| send_prompt_decision(state, "cancel", None),
                    "取消"
                }
                button {
                    r#type: "button",
                    class: "p-btn p-primary",
                    onclick: move |_| send_prompt_decision(state, "approve", None),
                    "一致，继续连接"
                }
            }
        }
    } else {
        let body = if kind == "streamReplace" {
            "远端已有其他串流应用正在运行。是否结束它并打开所选应用？"
        } else {
            "应用新的屏幕设置需要重启当前远端串流会话，确认继续吗？"
        };
        rsx! {
            div { class: "p-modal-body",
                p { "{body}" }
            }
            div { class: "p-modal-foot",
                button {
                    r#type: "button",
                    class: "p-btn p-ghost",
                    onclick: move |_| send_prompt_decision(state, "cancel", None),
                    "取消"
                }
                button {
                    r#type: "button",
                    class: "p-btn p-primary",
                    onclick: move |_| send_prompt_decision(state, "approve", None),
                    "确认继续"
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppCategory {
    Desktop,
    Game,
    Tool,
    Other,
}

fn classify_app(name: &str) -> AppCategory {
    let lower = name.to_lowercase();
    if lower.contains("desktop") || lower.contains("桌面") || lower == "windows" {
        AppCategory::Desktop
    } else if lower.contains("steam")
        || lower.contains("epic")
        || lower.contains("xbox")
        || lower.contains("playnite")
        || lower.contains("game")
        || lower.contains("游戏")
    {
        AppCategory::Game
    } else if lower.contains("terminal")
        || lower.contains("powershell")
        || lower.contains("cmd")
        || lower.contains("code")
        || lower.contains("studio")
    {
        AppCategory::Tool
    } else {
        AppCategory::Other
    }
}

fn app_monogram(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "A".to_string())
}

fn render_apps_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let dev = s.apps_modal_device().cloned();
    let target = s.apps_modal_target();
    let profile_uuid = dev.as_ref().and_then(|d| d.id.as_deref()).and_then(|id| id.parse::<Uuid>().ok());
    let host_id = s.app_host_id.clone().unwrap_or_default();
    let fav_set: BTreeSet<u32> = dev
        .as_ref()
        .and_then(|d| d.favorite_apps.as_ref())
        .and_then(|map| map.get(&host_id))
        .cloned()
        .unwrap_or_default();
    let recent_names: Vec<String> = dev
        .as_ref()
        .and_then(|d| d.recent_apps.as_ref())
        .map(|list| list.iter().map(|a| a.name.to_lowercase()).collect())
        .unwrap_or_default();
    let filter = s.app_filter;
    let tab_gen = s.tab_transition_gen;
    let search = s.app_search.trim().to_lowercase();
    let mut apps: Vec<Application> = s
        .apps
        .iter()
        .filter(|app| {
            let match_q = search.is_empty() || app.name.to_lowercase().contains(&search);
            let match_tab = match filter {
                AppFilter::All => true,
                AppFilter::Recent => recent_names.contains(&app.name.to_lowercase()),
                AppFilter::Favorites => app.id.is_some_and(|id| fav_set.contains(&id)),
            };
            match_q && match_tab
        })
        .cloned()
        .collect();
    apps.sort_by_key(|app| {
        let is_fav = app.id.is_some_and(|id| fav_set.contains(&id));
        let is_desktop = classify_app(&app.name) == AppCategory::Desktop;
        let is_recent = recent_names.contains(&app.name.to_lowercase());
        (!is_fav, !is_desktop, !is_recent, app.name.to_lowercase())
    });
    let busy = s.busy;
    drop(s);

    let t_quit = target.clone();
    let t_refresh = target.clone();

    rsx! {
        div { class: "p-modal-body",
            div { class: "p-app-toolbar",
                input {
                    class: "p-field",
                    placeholder: "搜索远端应用或工作区…",
                    value: "{state.read().app_search}",
                    oninput: move |e| { state.write().app_search = e.value(); },
                }
                div { class: "p-tabs",
                    button {
                        r#type: "button",
                        class: if filter == AppFilter::All { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| { state.write().set_app_filter(AppFilter::All); },
                        "全部"
                    }
                    button {
                        r#type: "button",
                        class: if filter == AppFilter::Recent { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| { state.write().set_app_filter(AppFilter::Recent); },
                        "最近"
                    }
                    button {
                        r#type: "button",
                        class: if filter == AppFilter::Favorites { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| { state.write().set_app_filter(AppFilter::Favorites); },
                        "收藏"
                    }
                }
            }
            if apps.is_empty() {
                div {
                    key: "apps-tab-{tab_gen}",
                    class: "p-empty-state pl-tab-panel",
                    Icon { kind: IconKind::LayoutGrid, size: 28 }
                    p { "没有匹配的远端应用" }
                }
            } else {
                div {
                    key: "apps-tab-{tab_gen}",
                    class: "p-app-grid pl-tab-panel",
                    for app in apps {
                        {
                            let app_name = app.name.clone();
                            let app_id = app.id;
                            let t_launch = target.clone();
                            let is_fav = app.id.is_some_and(|id| fav_set.contains(&id));
                            let is_recent = recent_names.contains(&app.name.to_lowercase());
                            let hid = host_id.clone();
                            let cat = classify_app(&app.name);
                            let badge_cls = match cat {
                                AppCategory::Desktop => "p-app-badge is-desktop",
                                AppCategory::Game => "p-app-badge is-game",
                                AppCategory::Tool => "p-app-badge is-tool",
                                AppCategory::Other => "p-app-badge",
                            };
                            let subtitle = if is_fav {
                                "已收藏 · 点击直连"
                            } else if is_recent {
                                "最近使用"
                            } else {
                                match cat {
                                    AppCategory::Desktop => "完整桌面环境",
                                    AppCategory::Game => "游戏平台",
                                    AppCategory::Tool => "效率与工具",
                                    AppCategory::Other => "远端应用",
                                }
                            };
                            let mono = app_monogram(&app.name);
                            rsx! {
                                div { class: "p-app-tile pl-interactive",
                                    button {
                                        r#type: "button",
                                        class: "p-app-launch",
                                        disabled: busy,
                                        onclick: move |_| {
                                            start_stream(state, t_launch.clone(), app_name.clone(), app_id, None);
                                        },
                                        div { class: "{badge_cls}",
                                            match cat {
                                                AppCategory::Desktop => rsx! { Icon { kind: IconKind::Monitor, size: 18 } },
                                                AppCategory::Game => rsx! { Icon { kind: IconKind::Gamepad2, size: 18 } },
                                                AppCategory::Tool => rsx! { Icon { kind: IconKind::Terminal, size: 18 } },
                                                AppCategory::Other => rsx! { span { "{mono}" } },
                                            }
                                        }
                                        div { class: "p-app-info",
                                            strong { "{app.name}" }
                                            small { "{subtitle}" }
                                        }
                                        span { class: "p-app-arrow",
                                            Icon { kind: IconKind::ArrowUpRight, size: 15 }
                                        }
                                    }
                                    if let (Some(pid), Some(aid)) = (profile_uuid, app_id) {
                                        if !hid.is_empty() {
                                            div { class: "p-app-actions",
                                                button {
                                                    r#type: "button",
                                                    class: if is_fav { "p-icon-button p-star-btn is-fav" } else { "p-icon-button p-star-btn" },
                                                    "aria-label": if is_fav { "取消收藏" } else { "收藏应用" },
                                                    disabled: busy,
                                                    onclick: move |_| {
                                                        spawn_action(
                                                            state,
                                                            Action::SetAppFavorite {
                                                                profile: pid,
                                                                host_id: hid.clone(),
                                                                app_id: aid,
                                                                favorite: !is_fav,
                                                            },
                                                            "正在保存应用收藏…",
                                                        );
                                                    },
                                                    Icon { kind: IconKind::Star, size: 15, filled: is_fav }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-danger",
                disabled: busy,
                onclick: move |_| spawn_action(state, Action::Quit(t_quit.clone()), "正在关闭远端应用…"),
                Icon { kind: IconKind::Power, size: 15 }
                span { "关闭远端应用" }
            }
            button {
                r#type: "button",
                class: "p-btn p-secondary",
                disabled: busy,
                onclick: move |_| spawn_action(state, Action::Apps(t_refresh.clone()), "正在刷新应用列表…"),
                Icon { kind: IconKind::RefreshCw, size: 15 }
                span { "刷新" }
            }
        }
    }
}

fn render_displays_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let displays = s.displays_for_selected().to_vec();
    let dev = s.selected_device().cloned();
    let current_disp = s
        .draft_display
        .clone()
        .or_else(|| dev.as_ref().and_then(|d| d.display_id.clone()));
    let busy = s.busy;
    let can_reconfigure = s.can_reconfigure_active_stream();
    let streaming_selected = s.is_streaming_selected_device();
    drop(s);

    let dev_id = dev.as_ref().and_then(|d| d.id.clone()).unwrap_or_default();
    let dev_target = dev.as_ref().map(|d| d.target().to_owned()).unwrap_or_default();
    let dev_settings = resolve_display_modal_settings(
        dev.as_ref(),
        crate::devices::load_default_stream_settings,
    );
    let dev_id_auto = dev_id.clone();
    let dev_target_auto = dev_target.clone();
    let dev_settings_auto = dev_settings.clone();
    let action_disabled = if streaming_selected { !can_reconfigure } else { busy } || dev_id.is_empty();

    rsx! {
        div { class: "p-modal-body",
            button {
                r#type: "button",
                class: "p-list-item",
                disabled: action_disabled,
                onclick: move |_| {
                    if can_reconfigure {
                        {
                            let mut st = state.write();
                            st.draft_display = None;
                            if st.privacy_target.as_deref() == Some(dev_target_auto.as_str()) {
                                st.privacy_target = None;
                            }
                            st.navigate_to_modal(ModalKind::Settings);
                        }
                        apply_active_stream_reconfigure(state);
                    } else {
                        {
                            let mut st = state.write();
                            st.draft_display = None;
                            if st.privacy_target.as_deref() == Some(dev_target_auto.as_str()) {
                                st.privacy_target = None;
                            }
                        }
                        spawn_action(
                            state,
                            Action::Configure(dev_id_auto.clone(), dev_settings_auto.clone(), None),
                            "正在保存显示器设置…",
                        );
                    }
                },
                Icon { kind: IconKind::Monitor, size: 17 }
                span {
                    strong {
                        "自动选择显示器"
                        if current_disp.is_none() {
                            span { class: "p-badge", " 当前" }
                        }
                    }
                    small { "跟随远端主机默认主屏" }
                }
                Icon { kind: IconKind::ChevronRight, size: 16 }
            }
            for disp in displays {
                {
                    let did = disp.device_id.clone();
                    let is_curr = current_disp.as_deref() == Some(did.as_str());
                    let pid = dev_id.clone();
                    let target_for_disp = dev_target.clone();
                    let stgs = dev_settings.clone();
                    let mut meta_parts: Vec<String> = Vec::new();
                    if let (Some(w), Some(h)) = (disp.width, disp.height) {
                        meta_parts.push(format!("{w}x{h}"));
                    }
                    if let Some(scale) = disp.scale_percent {
                        meta_parts.push(format!("{scale}%"));
                    }
                    meta_parts.push(disp.device_id.clone());
                    let subtitle = meta_parts.join(" · ");
                    let kind_badge = if disp.is_virtual { " 虚拟屏" } else { " 物理屏" };
                    rsx! {
                        button {
                            r#type: "button",
                            class: "p-list-item",
                            disabled: action_disabled,
                            onclick: move |_| {
                                if can_reconfigure {
                                    {
                                        let mut st = state.write();
                                        st.draft_display = Some(did.clone());
                                        if st.privacy_target.as_deref() == Some(target_for_disp.as_str()) {
                                            st.privacy_target = None;
                                        }
                                        st.navigate_to_modal(ModalKind::Settings);
                                    }
                                    apply_active_stream_reconfigure(state);
                                } else {
                                    {
                                        let mut st = state.write();
                                        st.draft_display = Some(did.clone());
                                        if st.privacy_target.as_deref() == Some(target_for_disp.as_str()) {
                                            st.privacy_target = None;
                                        }
                                    }
                                    spawn_action(
                                        state,
                                        Action::Configure(pid.clone(), stgs.clone(), Some(did.clone())),
                                        "正在保存显示器设置…",
                                    );
                                }
                            },
                            Icon { kind: IconKind::Monitor, size: 17 }
                            span {
                                strong {
                                    "{disp.name}"
                                    span { class: "p-badge", "{kind_badge}" }
                                    if disp.is_primary {
                                        span { class: "p-badge", " 主屏" }
                                    }
                                    if is_curr {
                                        span { class: "p-badge", " 当前" }
                                    }
                                }
                                small { "{subtitle}" }
                            }
                            Icon { kind: IconKind::ChevronRight, size: 16 }
                        }
                    }
                }
            }
        }
    }
}

fn start_ssh_worker(mut state: Signal<MatteUiState>, profile: SshProfile, dev_uuid: Option<Uuid>) {
    let tx = state.read().tx.clone();
    let cancel = Arc::new(AtomicBool::new(false));
    let (in_tx, mut in_rx) = tokio_mpsc::unbounded_channel::<Vec<u8>>();
    let session_id = {
        let mut s = state.write();
        s.disconnect_ssh();
        s.ssh_lines.clear();
        s.ssh_connecting = true;
        s.ssh_connected = false;
        s.ssh_pending_trust = None;
        s.ssh_status = "正在建立加密 SSH 会话…".to_string();
        s.ssh_input_tx = Some(SshInputChannel(in_tx));
        s.ssh_cancel = Some(cancel.clone());
        s.ssh_serial
    };
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
            let _ = tx.send(UiEvent::SshStatus {
                session: session_id,
                connected: false,
                message: "无法创建 SSH 运行时。".to_string(),
                trust_required: None,
            });
            return;
        };
        rt.block_on(async move {
            let store = match ssh_store() {
                Ok(s) => s,
                Err(e) => {
                    let _ = tx.send(UiEvent::SshStatus {
                        session: session_id,
                        connected: false,
                        message: e.to_string(),
                        trust_required: None,
                    });
                    return;
                }
            };
            if let Some(uid) = dev_uuid {
                let _ = store.save_profile(uid, &profile);
            }
            let pin = match store.host_pin(&profile) {
                Ok(p) => p,
                Err(e) => {
                    let _ = tx.send(UiEvent::SshStatus {
                        session: session_id,
                        connected: false,
                        message: e.to_string(),
                        trust_required: None,
                    });
                    return;
                }
            };
            let identity = match store.device_identity() {
                Ok(i) => i,
                Err(e) => {
                    let _ = tx.send(UiEvent::SshStatus {
                        session: session_id,
                        connected: false,
                        message: e.to_string(),
                        trust_required: None,
                    });
                    return;
                }
            };
            let session = match SshSession::connect(&profile, pin.as_ref(), &identity, &cancel).await {
                Ok(s) => s,
                Err(ssh::Error::TrustRequired(new_pin)) => {
                    let _ = tx.send(UiEvent::SshStatus {
                        session: session_id,
                        connected: false,
                        message: format!("请核对主机密钥指纹：{}", new_pin.fingerprint()),
                        trust_required: Some((profile, new_pin)),
                    });
                    return;
                }
                Err(e) => {
                    let _ = tx.send(UiEvent::SshStatus {
                        session: session_id,
                        connected: false,
                        message: e.to_string(),
                        trust_required: None,
                    });
                    return;
                }
            };
            let mut terminal = match session.open_terminal(80, 24, &cancel).await {
                Ok(t) => t,
                Err(e) => {
                    let _ = session.close(&AtomicBool::new(false)).await;
                    let _ = tx.send(UiEvent::SshStatus {
                        session: session_id,
                        connected: false,
                        message: e.to_string(),
                        trust_required: None,
                    });
                    return;
                }
            };
            let _ = tx.send(UiEvent::SshStatus {
                session: session_id,
                connected: true,
                message: format!("已连接 {}@{}", profile.user(), profile.endpoint()),
                trust_required: None,
            });
            let mut parser = vt100::Parser::new(
                NonZeroU16::new(24).unwrap(),
                NonZeroU16::new(80).unwrap(),
                500,
            );
            loop {
                tokio::select! {
                    maybe_bytes = in_rx.recv() => match maybe_bytes {
                        Some(bytes) => {
                            if terminal.send(&bytes, &cancel).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    },
                    ev = terminal.read(&cancel) => match ev {
                        Ok(ssh::TerminalEvent::Output(bytes)) | Ok(ssh::TerminalEvent::ErrorOutput(bytes)) => {
                            parser.process(&bytes);
                            let screen = parser.screen().contents();
                            let _ = tx.send(UiEvent::SshOutput(session_id, screen));
                        }
                        Ok(ssh::TerminalEvent::Exit(_)) | Ok(ssh::TerminalEvent::Closed) | Err(_) => break,
                    }
                }
            }
            let _ = terminal.close(&AtomicBool::new(false)).await;
            let _ = session.close(&AtomicBool::new(false)).await;
            let _ = tx.send(UiEvent::SshStatus {
                session: session_id,
                connected: false,
                message: "SSH 会话已断开".to_string(),
                trust_required: None,
            });
        });
    });
}

fn render_ssh_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let dev = s.selected_device().cloned();
    let dev_name = dev.as_ref().map(|d| d.name.clone()).unwrap_or_else(|| "主机".to_string());
    let dev_id = dev.as_ref().and_then(|d| d.id.clone());
    let host_val = s.ssh_host.clone();
    let port_val = s.ssh_port.clone();
    let user_val = s.ssh_user.clone();
    let connected = s.ssh_connected;
    let connecting = s.ssh_connecting;
    let status = s.ssh_status.clone();
    let trust = s.ssh_pending_trust.clone();
    let lines = s.ssh_lines.join("\n");
    let cmd_val = s.ssh_cmd.clone();
    drop(s);

    rsx! {
        div { class: "p-modal-body",
            div { class: "p-grid-2",
                div {
                    label { class: "p-form-field", "SSH 主机" }
                    input {
                        class: "p-field",
                        disabled: connected || connecting,
                        value: "{host_val}",
                        oninput: move |e| { state.write().ssh_host = e.value(); },
                    }
                }
                div {
                    label { class: "p-form-field", "端口" }
                    input {
                        class: "p-field",
                        disabled: connected || connecting,
                        value: "{port_val}",
                        oninput: move |e| { state.write().ssh_port = e.value(); },
                    }
                }
            }
            label { class: "p-form-field", "SSH 用户名" }
            input {
                class: "p-field",
                disabled: connected || connecting,
                placeholder: "例如 Administrator 或 piulink",
                value: "{user_val}",
                oninput: move |e| { state.write().ssh_user = e.value(); },
            }
            if !status.is_empty() {
                div { class: "p-banner",
                    Icon { kind: IconKind::Terminal, size: 16 }
                    span { "{status}" }
                }
            }
            if let Some((prof, pin)) = trust {
                div { class: "p-banner",
                    Icon { kind: IconKind::Shield, size: 16 }
                    span { "是否信任并保存该 SSH 主机指纹？" }
                    button {
                        r#type: "button",
                        class: "p-btn p-primary",
                        onclick: move |_| {
                            if let Ok(store) = ssh_store() {
                                if let Err(e) = store.remember_host(&prof, &pin) {
                                    announce(state, e.to_string());
                                    return;
                                }
                                let uid = dev_id.as_deref().and_then(|v| Uuid::parse_str(v).ok());
                                start_ssh_worker(state, prof.clone(), uid);
                            }
                        },
                        "信任并连接"
                    }
                }
            }
            div { class: "p-terminal", style: "margin-top: 12px;",
                div { class: "p-terminal-top",
                    span { "{dev_name}" }
                    small { if connected { "SSH 已连接" } else { "SSH" } }
                }
                pre { class: "p-terminal-log", "{lines}" }
                form {
                    class: "p-terminal-form",
                    onsubmit: move |e| {
                        e.prevent_default();
                        let cmd = {
                            let mut st = state.write();
                            let c = st.ssh_cmd.clone();
                            st.ssh_cmd.clear();
                            c
                        };
                        let channel = { let s = state.read(); s.ssh_input_tx.clone().filter(|_| s.ssh_connected) };
                        if let Some(ch) = channel {
                            let mut bytes = cmd.into_bytes();
                            bytes.push(b'\r');
                            let _ = ch.0.send(bytes);
                        } else {
                            announce(state, "请先连接 SSH 终端");
                        }
                    },
                    label { "$" }
                    input {
                        autocomplete: "off",
                        disabled: !connected,
                        placeholder: if connected { "输入命令并回车…" } else { "连接后输入命令…" },
                        value: "{cmd_val}",
                        oninput: move |e| { state.write().ssh_cmd = e.value(); },
                    }
                }
            }
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-ghost",
                onclick: move |_| {
                    let tx = state.read().tx.clone();
                    std::thread::spawn(move || {
                        let res = ssh_store()
                            .and_then(|s| s.device_identity())
                            .and_then(|id| id.public_key())
                            .map_err(|e| e.to_string());
                        let _ = tx.send(UiEvent::SshPublicKey(res));
                    });
                },
                Icon { kind: IconKind::Copy, size: 15 }
                span { "复制设备公钥" }
            }
            if dev.as_ref().and_then(|d| d.id.as_ref()).is_some() {
                button {
                    r#type: "button",
                    class: "p-btn p-secondary",
                    onclick: move |_| {
                        state.write().modal = ModalKind::Transfer;
                    },
                    "打开文件传输"
                }
            }
            if connected || connecting {
                button {
                    r#type: "button",
                    class: "p-btn p-danger",
                    onclick: move |_| {
                        let mut st = state.write();
                        st.disconnect_ssh();
                        st.ssh_status = "SSH 会话已断开".into();
                    },
                    "断开连接"
                }
            } else {
                button {
                    r#type: "button",
                    class: "p-btn p-primary",
                    onclick: move |_| {
                        let (h, p, u, uid) = {
                            let st = state.read();
                            (
                                st.ssh_host.clone(),
                                st.ssh_port.trim().parse::<u16>().ok().filter(|port| *port != 0),
                                st.ssh_user.clone(),
                                st.selected_device()
                                    .and_then(|d| d.id.as_deref())
                                    .and_then(|v| Uuid::parse_str(v).ok()),
                            )
                        };
                        let Some(p) = p else {
                            announce(state, "请输入 1–65535 之间的 SSH 端口");
                            return;
                        };
                        match SshProfile::new(&h, p, &u) {
                            Ok(profile) => start_ssh_worker(state, profile, uid),
                            Err(err) => announce(state, err.to_string()),
                        }
                    },
                    "连接终端"
                }
            }
        }
    }
}

fn start_send_paths(mut state: Signal<MatteUiState>, target: String, paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    let summary = match files::selection_description(&paths) {
        Ok(desc) => desc,
        Err(err) => {
            announce(state, err);
            return;
        }
    };
    let (id, tx) = {
        let mut st = state.write();
        st.transfer_serial += 1;
        let id = st.transfer_serial;
        st.transfers.push(TransferItem {
            id,
            name: summary.clone(),
            detail: "正在连接文件传输服务…".to_string(),
            progress: 0.0,
            status: TransferStatus::Sending,
        });
        (id, st.tx.clone())
    };
    std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        let res = (|| -> Result<(), String> {
            let resolved = crate::devices::routes::resolve_for_stream(&target, &cancel)?;
            let route = resolved.tunnel;
            let tunnel = route.as_ref().and_then(crate::invite::Route::file_route);
            let session = match resolved.paired_peer {
                Some(host) => FileSession::from_paired(host, tunnel)?,
                None => FileSession::open(&resolved.address, tunnel, &cancel)?,
            };
            session.send(&paths, &cancel, |p| {
                let pct = if p.size == 0 {
                    100.0
                } else {
                    (p.bytes_sent as f64 / p.size as f64) * 100.0
                };
                let phase = if p.saved {
                    "远端已保存"
                } else if p.is_directory && p.size == 0 {
                    "正在打包目录"
                } else {
                    "正在发送"
                };
                let _ = tx.send(UiEvent::FileProgress {
                    id,
                    progress: pct,
                    detail: format!("{phase} {}/{} · {}", p.number, p.total_files, p.name),
                    status: TransferStatus::Sending,
                });
            })
        })();
        match res {
            Ok(()) => {
                let _ = tx.send(UiEvent::FileProgress {
                    id,
                    progress: 100.0,
                    detail: "远端已确认保存".to_string(),
                    status: TransferStatus::Done,
                });
            }
            Err(err) => {
                let _ = tx.send(UiEvent::FileProgress {
                    id,
                    progress: 0.0,
                    detail: err,
                    status: TransferStatus::Failed,
                });
            }
        }
    });
}

fn render_transfer_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let dev = s.selected_device().cloned();
    let target = dev.as_ref().map(|d| d.target().to_owned()).unwrap_or_default();
    let dev_name = dev.as_ref().map(|d| d.name.clone()).unwrap_or_else(|| "设备".to_string());
    let transfers = s.transfers.clone();
    let recv_port = s.receiver_port;
    let recv_requested = s.receiver_request.is_some();
    let recv_dev = s.receiver_device.clone();
    let picker_busy = s.file_picker_busy;
    drop(s);

    let t_file = target.clone();
    let t_dir = target.clone();
    let t_recv = target.clone();

    rsx! {
        div { class: "p-modal-body",
            div { class: "p-banner",
                span { class: if recv_port.is_some() { "p-dot online" } else { "p-dot" } }
                span {
                    if let Some(port) = recv_port {
                        "本机接收监听中 · 端口 {port} ({recv_dev})"
                    } else if recv_requested {
                        "正在开启本机文件接收 ({recv_dev})"
                    } else {
                        "本机文件接收未启动"
                    }
                }
                if recv_requested {
                    button {
                        r#type: "button",
                        class: "p-text-button",
                        onclick: move |_| {
                            state.write().stop_receiver();
                            announce(state, "已停止接收服务");
                        },
                        "停止接收"
                    }
                } else {
                    button {
                        r#type: "button",
                        class: "p-text-button",
                        disabled: target.is_empty(),
                        onclick: move |_| {
                            spawn_background_receiver(state, t_recv.clone(), dev_name.clone());
                            announce(state, "正在开启本机文件接收…");
                        },
                        "开启接收"
                    }
                }
            }
            if transfers.is_empty() {
                div { class: "p-empty-state",
                    Icon { kind: IconKind::Files, size: 30 }
                    p { "还没有文件传输任务" }
                    small { "选择本地文件或文件夹，通过加密 TLS 通道发送到对方下载目录。" }
                }
            } else {
                div { class: "p-transfer-list",
                    for item in transfers {
                        {
                            let pct = item.progress.round() as i32;
                            let bar_style = format!("width: {:.0}%;", item.progress);
                            rsx! {
                                div { class: "p-queue-item",
                                    Icon { kind: IconKind::File, size: 17 }
                                    div { class: "p-queue-body",
                                        strong { "{item.name}" }
                                        small { "{item.detail} · {pct}%" }
                                        div { class: "p-mini-progress",
                                            span { style: "{bar_style}" }
                                        }
                                    }
                                    if item.status == TransferStatus::Done {
                                        Icon { kind: IconKind::CircleCheck, size: 18 }
                                    } else if item.status == TransferStatus::Failed {
                                        Icon { kind: IconKind::CircleAlert, size: 18 }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-ghost",
                onclick: move |_| match files::inbox() {
                    Ok(folder) => {
                        let _ = std::fs::create_dir_all(&folder);
                        let _ = std::process::Command::new("explorer.exe").arg(folder).spawn();
                    }
                    Err(e) => announce(state, e),
                },
                Icon { kind: IconKind::Folder, size: 15 }
                span { "打开接收目录" }
            }
            button {
                r#type: "button",
                class: "p-btn p-secondary",
                disabled: target.is_empty() || picker_busy,
                onclick: move |_| {
                    let target = t_dir.clone();
                    let tx = {
                        let mut st = state.write();
                        if st.file_picker_busy {
                            return;
                        }
                        st.file_picker_busy = true;
                        st.tx.clone()
                    };
                    std::thread::spawn(move || {
                        let paths = unsafe { files::pick_folders(std::ptr::null_mut()) };
                        let _ = tx.send(UiEvent::TransferFilesPicked { target, paths });
                    });
                },
                "发送文件夹…"
            }
            button {
                r#type: "button",
                class: "p-btn p-primary",
                disabled: target.is_empty() || picker_busy,
                onclick: move |_| {
                    let target = t_file.clone();
                    let tx = {
                        let mut st = state.write();
                        if st.file_picker_busy {
                            return;
                        }
                        st.file_picker_busy = true;
                        st.tx.clone()
                    };
                    std::thread::spawn(move || {
                        let paths = unsafe { files::pick_files(std::ptr::null_mut()) };
                        let _ = tx.send(UiEvent::TransferFilesPicked { target, paths });
                    });
                },
                Icon { kind: IconKind::Plus, size: 15 }
                span { "发送文件…" }
            }
        }
    }
}

const COMMUNITY_LINKS: &[(&str, &str, &str, IconKind)] = &[
    (
        "GitHub 开源仓库",
        "ATIpiu/PiuLink-Community · 源代码、发布版本与 GPL-3.0 协议",
        URL_GITHUB_REPO,
        IconKind::Github,
    ),
    (
        "QQ 交流与 BUG 反馈群",
        "blog.atipiu.org/community · 玩家交流、联机答疑与问题反馈",
        URL_QQ_GROUP,
        IconKind::MessageCircle,
    ),
    (
        "提交 GitHub Issue",
        "报告客户端 / 被控端 BUG 或提交新功能建议",
        URL_GITHUB_ISSUES,
        IconKind::CircleAlert,
    ),
];

const SOCIAL_LINKS: &[(&str, &str, &str, IconKind)] = &[
    ("ATIPIU 个人博客", "blog.atipiu.org", URL_BLOG, IconKind::Globe),
    ("哔哩哔哩", "B 站主页 · 演示与教程", URL_BILIBILI, IconKind::Sparkles),
    ("小红书", "@ATIPIU · 桌面与日常动态", URL_XHS, IconKind::Sparkles),
    ("抖音", "@ATIPIU · 更新速览", URL_DOUYIN, IconKind::Globe),
];

#[component]
fn CommunitySections() -> Element {
    rsx! {
        section { class: "p-modal-group",
            div { class: "p-modal-group-title", "开源仓库与交流反馈" }
            for (title, desc, url, icon_kind) in COMMUNITY_LINKS.iter().copied() {
                button {
                    r#type: "button",
                    class: "p-list-item",
                    onclick: move |_| open_external_url(url),
                    Icon { kind: icon_kind, size: 17 }
                    span {
                        strong { "{title}" }
                        small { "{desc}" }
                    }
                    Icon { kind: IconKind::ArrowUpRight, size: 16 }
                }
            }
        }
        section { class: "p-modal-group",
            div { class: "p-modal-group-title", "作者博客与社交媒体" }
            div { class: "p-social-grid",
                for (title, desc, url, icon_kind) in SOCIAL_LINKS.iter().copied() {
                    button {
                        r#type: "button",
                        class: "p-social-card pl-interactive",
                        onclick: move |_| open_external_url(url),
                        span { class: "p-social-card-icon",
                            Icon { kind: icon_kind, size: 16 }
                        }
                        span { class: "p-social-card-body",
                            strong { "{title}" }
                            small { "{desc}" }
                        }
                        Icon { kind: IconKind::ArrowUpRight, size: 14 }
                    }
                }
            }
        }
    }
}

fn render_about_modal(mut state: Signal<MatteUiState>) -> Element {
    let exe_path = state.read().exe_path.clone();
    let ver_label = settings::installed_version_label(&exe_path);

    rsx! {
        div { class: "p-modal-body",
            section { class: "p-modal-group",
                div { class: "p-about-hero",
                    div { class: "p-about-id",
                        span { class: "p-about-mark",
                            PiuLinkMark { size: 22 }
                        }
                        div { class: "p-about-meta",
                            h3 { "PiuLink Windows 客户端" }
                            p { "开源跨平台低延迟远程桌面与游戏串流 · GPL-3.0" }
                        }
                    }
                    span { class: "p-badge", "v{ver_label}" }
                }
            }
            CommunitySections {}
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-secondary",
                onclick: move |_| {
                    let mut st = state.write();
                    st.set_settings_scope(SettingsScope::Client);
                    st.set_settings_tab(SettingsTab::Updates);
                    st.navigate_to_modal(ModalKind::Settings);
                },
                "检查版本更新"
            }
            button {
                r#type: "button",
                class: "p-btn p-primary",
                onclick: move |_| { state.write().modal = ModalKind::None; },
                "关闭"
            }
        }
    }
}

fn render_host_password_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let exe_path = s.exe_path.clone();
    let tx = s.tx.clone();
    let host = s.local_host.clone();
    let busy = s.local_host_busy;
    let new_pwd = s.host_new_pwd_input.clone();
    let pwd_err = s.host_pwd_error.clone();
    let confirm_disconnect = s.host_pwd_confirm_disconnect;
    drop(s);

    rsx! {
        div { class: "p-modal-body",
            if confirm_disconnect {
                div { class: "p-banner", style: "margin-top: 0;",
                    strong { "查看或修改访问密码将立即断开当前连接" }
                    p { class: "p-note", style: "margin: 6px 0 0;",
                        "为防止远端控制者在不知道原密码的情况下查看/重置密码并将自己设为信任，继续操作会先立即断开当前远端连接，再进入密码管理。"
                    }
                }
            } else {
                p { class: "p-note", style: "margin-top: 0;",
                    if host.has_password {
                        "远端设备首次连接本机时需验证此访问密码（8 到 128 个字符）；本机修改或重置无需旧密码。"
                    } else {
                        "设置本机远程连接访问密码（8 到 128 个字符），设置后可用于远端连接、开启公网邀请与设为信任设备。"
                    }
                }
                if host.has_password {
                    LocalPasswordField { state }
                }
                label { class: "p-form-field",
                    if host.has_password { "设置 / 重置访问密码（无需旧密码）" } else { "设置访问密码" }
                }
                input {
                    class: "p-field",
                    r#type: "password",
                    placeholder: "输入新的访问密码（8-128 个字符）",
                    value: "{new_pwd}",
                    oninput: move |e| {
                        let mut st = state.write();
                        st.host_new_pwd_input = e.value();
                        st.host_pwd_error.clear();
                    },
                }
                if !pwd_err.is_empty() {
                    p { class: "p-form-error", "{pwd_err}" }
                }
            }
        }
        div { class: "p-modal-foot",
            if confirm_disconnect {
                button {
                    r#type: "button",
                    class: "p-btn p-secondary",
                    onclick: move |_| {
                        let mut st = state.write();
                        clear_host_passwords(&mut st);
                        st.navigate_to_modal(ModalKind::Settings);
                    },
                    "取消"
                }
                button {
                    r#type: "button",
                    class: "p-btn p-primary",
                    disabled: busy,
                    onclick: move |_| {
                        state.write().host_pwd_confirm_disconnect = false;
                        spawn_host_action(state, "disconnectStream", "已断开当前远端连接");
                    },
                    "断开连接并继续"
                }
            } else {
                button {
                    r#type: "button",
                    class: "p-btn p-secondary",
                    onclick: move |_| {
                        let mut st = state.write();
                        clear_host_passwords(&mut st);
                        st.navigate_to_modal(ModalKind::Settings);
                    },
                    "取消"
                }
                button {
                    r#type: "button",
                    class: "p-btn p-primary",
                    disabled: busy,
                    onclick: move |_| {
                        let next = Zeroizing::new(state.read().host_new_pwd_input.clone());
                        let len = next.chars().count();
                        if !(8..=128).contains(&len)
                            || next.chars().all(char::is_whitespace)
                            || next.chars().any(char::is_control)
                        {
                            state.write().host_pwd_error = "请输入 8 到 128 个字符的访问密码，不能全为空白或包含控制字符。".to_string();
                            return;
                        }
                        state.write().local_host_busy = true;
                        let exe = exe_path.clone();
                        let tx = tx.clone();
                        std::thread::spawn(move || {
                            let stop = AtomicBool::new(false);
                            let result = settings::set_local_password(&exe, None, &next, &stop);
                            let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                kind: HostUpdateKind::Password,
                                result,
                                notice: if host.has_password { "本机访问密码已更新" } else { "本机访问密码已设置" },
                                clear_passwords: true,
                            });
                        });
                        state.write().navigate_to_modal(ModalKind::Settings);
                    },
                    "保存"
                }
            }
        }
    }
}

fn render_client_settings_only(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let tab = s.settings_tab;
    let tab_gen = s.tab_transition_gen;
    let exe_path = s.exe_path.clone();
    let dev = s.selected_device().cloned();
    let dev_id = dev.as_ref().and_then(|d| d.id.clone()).unwrap_or_default();
    let privacy_device = dev.as_ref().map(|d| d.target().to_owned());
    let privacy_enabled = privacy_device.is_some() && s.privacy_target == privacy_device;
    let dev_codec_modes = dev
        .as_ref()
        .and_then(|d| s.host_codec_modes.get(d.target()).copied());
    let codec_options = available_video_codecs(dev_codec_modes);
    let gamepad_modes = dev.as_ref().and_then(|d| s.host_gamepad_modes.get(d.target())).cloned().unwrap_or_default();
    let stgs = s.draft_settings.clone();
    let draft_display = s.draft_display.clone();
    let display_caps = resolve_display_capabilities(
        s.displays_for_selected(),
        draft_display.as_deref(),
        privacy_enabled,
        &stgs.resolution,
        stgs.frames_per_second,
        stgs.extras.display_scale_percent,
    );
    let loaded_displays_count = s.displays_for_selected().len();
    let streaming_selected = s.is_streaming_selected_device();
    let can_reconfigure = s.can_reconfigure_active_stream();
    let reconfiguring = s.pending_reconfigure.is_some();
    let selected_gamepad = if gamepad_modes.contains(&stgs.extras.host_gamepad.as_str()) { stgs.extras.host_gamepad.clone() } else { String::new() };
    let custom_port_enabled = s.custom_port_enabled;
    let custom_port_input = s.custom_port_input.clone();
    let custom_port_error = s.custom_port_error.clone();
    let current_theme = s.matte_theme;
    let transparent = s.transparent;
    let reduced = s.reduced_motion;
    let logs_txt = s.logs_text.clone();
    let logs_loading = s.logs_loading;
    let diag_desc = s.diag_desc.clone();
    let diag_busy = s.diag_busy;
    let diag_res = s.diag_result.clone();
    let diag_confirm_open = s.diag_confirm_open;
    let diag_preview = s.diag_preview.clone();
    let upd_busy = s.update_busy;
    let upd_status = s.update_status.clone();
    let upd_rel = s.update_release.clone();
    let prepared_update = s.prepared_update.clone();
    let _host_port_display = if s.local_host.host_port == 0 {
        crate::devices::DEFAULT_PORT
    } else {
        s.local_host.host_port
    };
    let busy = s.busy;
    drop(s);

    let ver_label = settings::installed_version_label(&exe_path);
    let exe_upd = exe_path.clone();
    let exe_dl = exe_path.clone();

    rsx! {
        div { class: "p-modal-body",
                div { class: "p-tabs",
                    button {
                        r#type: "button",
                        class: if tab == SettingsTab::Stream { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| { state.write().set_settings_tab(SettingsTab::Stream); },
                        "画面与连接"
                    }
                    button {
                        r#type: "button",
                        class: if tab == SettingsTab::Appearance { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| { state.write().set_settings_tab(SettingsTab::Appearance); },
                        "外观体验"
                    }
                    button {
                        r#type: "button",
                        class: if tab == SettingsTab::Diagnostics { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| {
                            {
                                let mut st = state.write();
                                st.set_settings_tab(SettingsTab::Diagnostics);
                                st.logs_loading = true;
                            }
                            let tx = state.read().tx.clone();
                            std::thread::spawn(move || {
                                let _ = tx.send(UiEvent::LogsLoaded(settings::load_logs()));
                            });
                        },
                        "日志与诊断"
                    }
                    button {
                        r#type: "button",
                        class: if tab == SettingsTab::Updates { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| { state.write().set_settings_tab(SettingsTab::Updates); },
                        "版本与更新"
                    }
                    button {
                        r#type: "button",
                        class: if tab == SettingsTab::Community { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| { state.write().set_settings_tab(SettingsTab::Community); },
                        "社区与反馈"
                    }
                }

                div {
                    key: "settings-tab-{tab_gen}",
                    class: "pl-tab-panel",
                    match tab {
                    SettingsTab::Stream => rsx! {
                        section { class: "p-modal-group",
                            div { class: "p-modal-group-title", "画面与码率" }
                        if streaming_selected || reconfiguring {
                            div { class: "p-banner", style: "margin-bottom: 10px;",
                                span {
                                    if reconfiguring {
                                        "正在保存设置并重连当前串流…"
                                    } else if can_reconfigure {
                                        "当前正在串流此设备，调整参数后点击下方「应用并重连」立即生效。"
                                    } else {
                                        "正在建立串流连接，首帧就绪后可应用新设置并重连。"
                                    }
                                }
                            }
                        }
                        if let Some(d) = dev {
                            div { class: "p-setting-row", style: "margin-top: 0;",
                                span { class: "p-note", style: "margin: 0;",
                                    "当前配置设备：{d.name}（同时更新默认设置）"
                                    if let Some(active_disp) = display_caps.active_display.as_ref() {
                                        {
                                            let kind = if active_disp.is_virtual { "虚拟屏" } else { "物理屏" };
                                            rsx! {
                                                small { "目标屏幕：{active_disp.name} · {kind}" }
                                            }
                                        }
                                    }
                                }
                                {
                                    let target_for_disp = d.target().to_owned();
                                    let can_open_cached = streaming_selected && loaded_displays_count > 0;
                                    rsx! {
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-ghost",
                                            disabled: busy && !can_open_cached,
                                            onclick: move |_| {
                                                if can_open_cached {
                                                    state.write().navigate_to_modal(ModalKind::Displays);
                                                } else {
                                                    spawn_action(state, Action::Displays(target_for_disp.clone()), "正在读取显示器列表…");
                                                }
                                            },
                                            "选择目标显示器"
                                        }
                                    }
                                }
                            }
                        } else {
                            p { class: "p-note", style: "margin-top: 0;", "当前保存为全局默认串流参数，新连接或未单独配置的设备将自动生效。" }
                        }
                        label { class: "p-setting-row",
                            span { "分辨率" }
                            select {
                                class: "p-field",
                                value: "{stgs.resolution}",
                                onchange: move |e| {
                                    state.write().draft_settings.resolution = e.value();
                                    persist_draft_settings(state);
                                },
                                for res_opt in display_caps.resolutions.iter() {
                                    option { value: "{res_opt}", selected: stgs.resolution == *res_opt, "{res_opt}" }
                                }
                            }
                        }
                        label { class: "p-setting-row",
                            span { "目标帧率" }
                            select {
                                class: "p-field",
                                value: "{stgs.frames_per_second}",
                                onchange: move |e| {
                                    if let Ok(v) = e.value().parse::<u16>() {
                                        state.write().draft_settings.frames_per_second = v;
                                        persist_draft_settings(state);
                                    }
                                },
                                for fps_opt in display_caps.fps_options.iter().copied() {
                                    option { value: "{fps_opt}", selected: stgs.frames_per_second == fps_opt, "{fps_opt} FPS" }
                                }
                            }
                        }
                        label { class: "p-form-field",
                            "目标码率 "
                            strong { "{stgs.bitrate_kbps / 1000} Mbps ({stgs.bitrate_kbps} Kbps)" }
                        }
                        input {
                            class: "p-range",
                            r#type: "range",
                            min: "5000",
                            max: "120000",
                            step: "1000",
                            value: "{stgs.bitrate_kbps}",
                            oninput: move |e| {
                                if let Ok(v) = e.value().parse::<u32>() {
                                    state.write().draft_settings.bitrate_kbps = v;
                                }
                            },
                            onchange: move |e| {
                                if let Ok(v) = e.value().parse::<u32>() {
                                    state.write().draft_settings.bitrate_kbps = v;
                                    persist_draft_settings(state);
                                }
                            },
                        }
                        label { class: "p-setting-row",
                            span { "自动码率策略" }
                            select {
                                class: "p-field",
                                value: if !stgs.auto_bitrate { "fixed" } else { stgs.auto_bitrate_preference.as_str() },
                                onchange: move |e| {
                                    let val = e.value();
                                    {
                                        let mut st = state.write();
                                        if val == "fixed" {
                                            st.draft_settings.auto_bitrate = false;
                                        } else {
                                            st.draft_settings.auto_bitrate = true;
                                            st.draft_settings.auto_bitrate_preference = val;
                                        }
                                    }
                                    persist_draft_settings(state);
                                },
                                option { value: "balanced", selected: stgs.auto_bitrate && stgs.auto_bitrate_preference == "balanced", "自动 · 均衡" }
                                option { value: "stable", selected: stgs.auto_bitrate && stgs.auto_bitrate_preference == "stable", "自动 · 稳定" }
                                option { value: "quality", selected: stgs.auto_bitrate && stgs.auto_bitrate_preference == "quality", "自动 · 画质" }
                                option { value: "fixed", selected: !stgs.auto_bitrate, "固定码率" }
                            }
                        }
                        label { class: "p-setting-row",
                            span { "视频编码" }
                            select {
                                class: "p-field",
                                value: if codec_options.contains(&stgs.video_codec.as_str()) { stgs.video_codec.as_str() } else { "auto" },
                                onchange: move |e| {
                                    state.write().draft_settings.video_codec = e.value();
                                    persist_draft_settings(state);
                                },
                                for codec in codec_options.iter().copied() {
                                    option { value: "{codec}", selected: stgs.video_codec == codec, "{codec}" }
                                }
                            }
                        }
                        label { class: "p-setting-row",
                            span { "隐私屏 · 本次打开客户端期间" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: privacy_enabled,
                                disabled: privacy_device.is_none(),
                                title: "连接时要求主机使用虚拟屏幕并关闭物理屏幕，无法满足时停止连接",
                                onchange: move |e| {
                                    state.write().privacy_target = if e.checked() { privacy_device.clone() } else { None };
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span { "高动态范围画面（HDR）" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.enable_hdr,
                                onchange: move |e| {
                                    state.write().draft_settings.enable_hdr = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "4:4:4 色度采样"
                                small { "Windows 支持原生 D3D11VA HEVC RExt 硬件解码，无需付费 HEVC 扩展" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.enable_yuv444,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.enable_yuv444 = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "色彩范围"
                                small { "解决画面发灰或暗部细节发闷，办公/高分屏推荐完整或自动" }
                            }
                            select {
                                class: "p-field",
                                value: "{stgs.extras.color_range}",
                                onchange: move |e| {
                                    state.write().draft_settings.extras.color_range = e.value();
                                    persist_draft_settings(state);
                                },
                                option { value: "auto", selected: stgs.extras.color_range == "auto", "自动" }
                                option { value: "limited", selected: stgs.extras.color_range == "limited", "受限 (16–235)" }
                                option { value: "full", selected: stgs.extras.color_range == "full", "完整 (0–255)" }
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "远程显示缩放"
                                small {
                                    if let Some(note) = display_caps.display_scaling_note {
                                        "{note}"
                                    } else {
                                        "高分屏办公可指定远程 DPI 缩放，0 表示沿用被控端默认"
                                    }
                                }
                            }
                            select {
                                class: "p-field",
                                disabled: !display_caps.supports_display_scaling,
                                value: "{stgs.extras.display_scale_percent}",
                                onchange: move |e| {
                                    if let Ok(v) = e.value().parse::<u16>() {
                                        state.write().draft_settings.extras.display_scale_percent = v;
                                        persist_draft_settings(state);
                                    }
                                },
                                for scale in display_caps.scale_options.iter().copied() {
                                    option {
                                        value: "{scale}",
                                        selected: stgs.extras.display_scale_percent == scale,
                                        if scale == 0 { "自动（沿用主机）" } else { "{scale}%" }
                                    }
                                }
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "内容自适应编码"
                                small { "根据画面静态文本或动态游戏场景自动调节码率与编码参数" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.content_adaptive,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.content_adaptive = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "丢包时优先保画质"
                                small { "弱网短时丢包时避免激进降码率，优先保持文字清晰度" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.hold_quality_on_loss,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.hold_quality_on_loss = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "串流时自动归集窗口"
                                small {
                                    if let Some(note) = display_caps.window_gathering_note {
                                        "{note}"
                                    } else {
                                        "开始串流时将散落在其他显示器的窗口自动汇集到串流目标屏"
                                    }
                                }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                disabled: !display_caps.supports_window_gathering,
                                checked: stgs.extras.gather_windows,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.gather_windows = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                    }
                    section { class: "p-modal-group",
                        div { class: "p-modal-group-title", "音频与输入" }
                        label { class: "p-setting-row",
                            span { "窗口模式" }
                            select {
                                class: "p-field",
                                value: "{stgs.display_mode}",
                                onchange: move |e| {
                                    state.write().draft_settings.display_mode = e.value();
                                    persist_draft_settings(state);
                                },
                                option { value: "fullscreen", selected: stgs.display_mode == "fullscreen", "全屏" }
                                option { value: "windowed", selected: stgs.display_mode == "windowed", "窗口" }
                                option { value: "borderless", selected: stgs.display_mode == "borderless", "无边框全屏" }
                            }
                        }
                        small { class: "p-hint", "全屏/串流快捷键：Ctrl + Alt + Shift + Q 断开 · X 切换全屏 · Z 释放鼠标 · S 性能统计" }
                        label { class: "p-setting-row",
                            span { "声道" }
                            select {
                                class: "p-field",
                                value: "{stgs.audio_configuration}",
                                onchange: move |e| {
                                    state.write().draft_settings.audio_configuration = e.value();
                                    persist_draft_settings(state);
                                },
                                option { value: "stereo", selected: stgs.audio_configuration == "stereo", "立体声" }
                                option { value: "5.1-surround", selected: stgs.audio_configuration == "5.1-surround", "5.1 环绕声" }
                                option { value: "7.1-surround", selected: stgs.audio_configuration == "7.1-surround", "7.1 环绕声" }
                            }
                        }
                        label { class: "p-setting-row",
                            span { "垂直同步 (VSync)" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.enable_vsync,
                                onchange: move |e| {
                                    state.write().draft_settings.enable_vsync = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span { "减少画面抖动" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.frame_pacing,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.frame_pacing = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span { "两端同时播放声音" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.play_audio_on_host,
                                onchange: move |e| {
                                    state.write().draft_settings.play_audio_on_host = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span { "切到其他窗口时静音" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.mute_on_focus_loss,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.mute_on_focus_loss = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span { "桌面绝对鼠标" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.desktop_mouse_mode,
                                onchange: move |e| {
                                    state.write().draft_settings.desktop_mouse_mode = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "捕获系统快捷键"
                                small { "控制 Alt+Tab、Win 键等系统热键何时透传给远程主机" }
                            }
                            select {
                                class: "p-field",
                                value: "{stgs.extras.capture_system_keys}",
                                onchange: move |e| {
                                    state.write().draft_settings.extras.capture_system_keys = e.value();
                                    persist_draft_settings(state);
                                },
                                option { value: "never", selected: stgs.extras.capture_system_keys == "never", "从不捕获" }
                                option { value: "fullscreen", selected: stgs.extras.capture_system_keys == "fullscreen", "仅全屏时捕获" }
                                option { value: "always", selected: stgs.extras.capture_system_keys == "always", "始终捕获" }
                            }
                        }
                        label { class: "p-setting-row",
                            span { "主机麦克风接收方式" }
                            select {
                                class: "p-field",
                                value: stgs.extras.microphone_backend.clone(),
                                onchange: move |e| {
                                    state.write().draft_settings.extras.microphone_backend = e.value();
                                    persist_draft_settings(state);
                                },
                                option { value: "", "由主机选择" }
                                option { value: "wasapi", "Windows 虚拟音频（WASAPI）" }
                                option { value: "usbip", "USB/IP 虚拟麦克风（需在会话中手动开启）" }
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "按需自动开启麦克风"
                                small { "检测到远端应用请求录音时自动开启本机麦克风透传" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.auto_microphone_on_demand,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.auto_microphone_on_demand = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        if !gamepad_modes.is_empty() {
                            label { class: "p-setting-row",
                                span { "主机模拟手柄类型" }
                                select {
                                    class: "p-field",
                                    value: selected_gamepad.clone(),
                                    onchange: move |e| {
                                        state.write().draft_settings.extras.host_gamepad = e.value();
                                        persist_draft_settings(state);
                                    },
                                    option { value: "", "沿用主机设置" }
                                    for mode in gamepad_modes {
                                        option { value: mode, {match mode { "x360" => "Xbox 360", "ds4" => "DualShock 4", "ds5" => "DualSense（USB/IP）", _ => "自动识别" }} }
                                    }
                                }
                            }
                        }
                        label { class: "p-setting-row",
                            span { "允许多个手柄" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.multi_controller,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.multi_controller = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "后台继续响应手柄"
                                small { "串流窗口失去焦点时仍向远端发送手柄输入" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.background_gamepad,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.background_gamepad = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "交换手柄 A/B 与 X/Y 键位"
                                small { "适配 Nintendo Switch 或日系布局手柄" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.swap_gamepad_face_buttons,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.swap_gamepad_face_buttons = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span { "手柄摇杆死区（{stgs.extras.gamepad_deadzone_percent}%）" }
                            select {
                                class: "p-field",
                                value: "{stgs.extras.gamepad_deadzone_percent}",
                                onchange: move |e| {
                                    if let Ok(v) = e.value().parse::<u8>() {
                                        state.write().draft_settings.extras.gamepad_deadzone_percent = v.min(20);
                                        persist_draft_settings(state);
                                    }
                                },
                                for dz in [0u8, 3, 5, 7, 10, 12, 15, 20] {
                                    option { value: "{dz}", selected: stgs.extras.gamepad_deadzone_percent == dz, "{dz}%" }
                                }
                            }
                        }
                        label { class: "p-setting-row",
                            span { "显示虚拟手柄" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.show_virtual_gamepad,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.show_virtual_gamepad = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span { "显示性能浮层" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.show_performance_overlay,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.show_performance_overlay = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                    }
                    section { class: "p-modal-group",
                        div { class: "p-modal-group-title", "办公、剪贴板与虚拟文件传输" }
                        label { class: "p-setting-row",
                            span {
                                "文本剪贴板同步"
                                small { "内置 4 层防回环保护（序列号、内容指纹、感知哈希与空读去抖）" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.share_clipboard,
                                onchange: move |e| {
                                    state.write().draft_settings.share_clipboard = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "剪贴板隐私保护"
                                small { "自动忽略密码管理器标记及受系统保护的敏感剪贴板内容" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.clipboard_privacy_filter,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.clipboard_privacy_filter = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "虚拟文件跨屏延迟拖拽"
                                small { "通过 OLE / NSPasteboard 按需 8 MiB 滑动窗口流式拉取远程文件" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.virtual_file_drag,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.virtual_file_drag = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                    }
                    section { class: "p-modal-group",
                        div { class: "p-modal-group-title", "高级网络端口（一般无需开启）" }
                        label { class: "p-setting-row",
                            span {
                                "使用自定义连接与扫描端口"
                                small { "未开启时，扫描和裸 IP 连接默认使用 {crate::devices::DEFAULT_PORT}" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: custom_port_enabled,
                                onchange: move |e| {
                                    let on = e.checked();
                                    let mut st = state.write();
                                    st.custom_port_enabled = on;
                                    st.custom_port_error.clear();
                                    if !on {
                                        st.custom_port_input = crate::devices::DEFAULT_PORT.to_string();
                                        drop(st);
                                        if let Err(err) = crate::devices::set_custom_port(None) {
                                            state.write().custom_port_error = err;
                                        } else {
                                            announce(state, format!("已恢复默认连接端口 {}", crate::devices::DEFAULT_PORT));
                                        }
                                    }
                                },
                            }
                        }
                        if custom_port_enabled {
                            div { class: "p-port-row",
                                input {
                                    class: "p-field",
                                    placeholder: "{crate::devices::DEFAULT_PORT}",
                                    value: "{custom_port_input}",
                                    oninput: move |e| {
                                        let mut st = state.write();
                                        st.custom_port_input = e.value();
                                        st.custom_port_error.clear();
                                    },
                                }
                                button {
                                    r#type: "button",
                                    class: "p-btn p-secondary",
                                    onclick: move |_| {
                                        let raw = state.read().custom_port_input.trim().to_string();
                                        match raw.parse::<u16>() {
                                            Ok(port) if (crate::devices::MIN_CUSTOM_PORT..=crate::devices::MAX_CUSTOM_PORT).contains(&port) => {
                                                if let Err(err) = crate::devices::set_custom_port(Some(port)) {
                                                    state.write().custom_port_error = err;
                                                } else {
                                                    state.write().custom_port_error.clear();
                                                    announce(state, format!("已保存自定义连接与扫描端口 {port}"));
                                                }
                                            }
                                            _ => {
                                                state.write().custom_port_error = format!(
                                                    "请输入 {}–{} 之间的端口。",
                                                    crate::devices::MIN_CUSTOM_PORT,
                                                    crate::devices::MAX_CUSTOM_PORT
                                                );
                                            }
                                        }
                                    },
                                    "保存端口"
                                }
                            }
                        }
                        if !custom_port_error.is_empty() {
                            p { class: "p-form-error", "{custom_port_error}" }
                        }
                    }
                    { render_rendezvous_servers_section(state) }
                },
                SettingsTab::Appearance => rsx! {
                    section { class: "p-modal-group",
                        div { class: "p-modal-group-title", "主题" }
                        div { class: "p-theme-grid",
                            for (theme_opt, label, thumb_cls) in [
                                (settings::MatteTheme::Light, "浅色", "p-theme-thumb is-light"),
                                (settings::MatteTheme::Dark, "深色", "p-theme-thumb is-dark"),
                                (settings::MatteTheme::System, "跟随系统", "p-theme-thumb is-system"),
                            ] {
                                button {
                                    r#type: "button",
                                    class: if current_theme == theme_opt { "p-theme-card is-active pl-interactive" } else { "p-theme-card pl-interactive" },
                                    onclick: move |_| {
                                        state.write().matte_theme = theme_opt;
                                        if let Err(err) = settings::save_matte_theme(theme_opt) {
                                            announce(state, err);
                                        }
                                    },
                                    div { class: "{thumb_cls}",
                                        div { class: "p-theme-mini-card" }
                                        div { class: "p-theme-mini-card" }
                                        if current_theme == theme_opt {
                                            span { class: "p-theme-check", "✓" }
                                        }
                                    }
                                    span { class: "p-theme-label", "{label}" }
                                }
                            }
                        }
                    }
                    section { class: "p-modal-group",
                        div { class: "p-modal-group-title", "界面效果" }
                        label { class: "p-setting-row",
                            span {
                                "透明效果"
                                small { "关闭后使用更实的雾面底色" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: transparent,
                                onchange: move |e| { state.write().transparent = e.checked(); },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "减少动态效果"
                                small { "减弱弹窗动画与过渡位移" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: reduced,
                                onchange: move |e| { state.write().reduced_motion = e.checked(); },
                            }
                        }
                        p { class: "p-note", "设置自动保存" }
                    }
                },
                SettingsTab::Diagnostics => rsx! {
                    section { class: "p-modal-group",
                        div { class: "p-modal-group-title", "客户端运行日志" }
                        div { class: "p-inline-actions", style: "margin-top: 0;",
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary",
                                disabled: logs_loading,
                                onclick: move |_| {
                                    state.write().logs_loading = true;
                                    let tx = state.read().tx.clone();
                                    std::thread::spawn(move || {
                                        let _ = tx.send(UiEvent::LogsLoaded(settings::load_logs()));
                                    });
                                },
                                "刷新日志"
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-ghost",
                                onclick: move |_| {
                                    let txt = state.read().logs_text.clone();
                                    if copy_text(&txt) {
                                        announce(state, "已复制日志");
                                    }
                                },
                                "复制日志"
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-ghost",
                                onclick: move |_| match settings::log_directory() {
                                    Ok(dir) => {
                                        let _ = std::fs::create_dir_all(&dir);
                                        let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
                                    }
                                    Err(e) => announce(state, e),
                                },
                                "打开日志目录"
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-danger",
                                onclick: move |_| match settings::clear_logs() {
                                    Ok(()) => {
                                        state.write().logs_text = "日志已清空。".to_string();
                                        announce(state, "日志已清空");
                                    }
                                    Err(e) => announce(state, e),
                                },
                                "清空"
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary",
                                onclick: move |_| trigger_export_skill(state),
                                Icon { kind: IconKind::ArrowDownToLine, size: 15 }
                                span { "导出 AI 诊断 Skill" }
                            }
                        }
                        pre { class: "p-log-box",
                            if logs_loading {
                                "正在读取日志…"
                            } else if logs_txt.trim().is_empty() {
                                "暂无运行日志，点击上方「刷新日志」加载最新记录。"
                            } else {
                                "{logs_txt}"
                            }
                        }
                    }
                    section { class: "p-modal-group",
                        div { class: "p-modal-group-title", "上传脱敏诊断摘要" }
                        label { class: "p-form-field", style: "margin-top: 4px;", "问题描述（可选，自动过滤 IP、路径与链接）" }
                        input {
                            class: "p-field",
                            placeholder: "例如：切换分辨率后连接超时",
                            value: "{diag_desc}",
                            oninput: move |e| {
                                let mut st = state.write();
                                st.diag_desc = e.value();
                                st.diag_confirm_open = false;
                                st.diag_preview.clear();
                            },
                        }
                        if !diag_confirm_open {
                            div { class: "p-inline-actions",
                                button {
                                    r#type: "button",
                                    class: "p-btn p-primary",
                                    disabled: diag_busy,
                                    onclick: move |_| {
                                        let (desc, exe, tx) = {
                                            let mut st = state.write();
                                            if st.diag_busy {
                                                return;
                                            }
                                            st.diag_busy = true;
                                            (st.diag_desc.clone(), st.exe_path.clone(), st.tx.clone())
                                        };
                                        std::thread::spawn(move || {
                                            let res = settings::preview_diagnostics_json(&exe, &desc);
                                            let _ = tx.send(UiEvent::DiagnosticsPreviewReady(desc, res));
                                        });
                                    },
                                    Icon { kind: IconKind::Upload, size: 15 }
                                    span { if diag_busy { "正在上传…" } else { "上传诊断日志" } }
                                }
                            }
                        } else {
                            div { class: "p-banner", style: "margin-top: 10px;",
                                Icon { kind: IconKind::Shield, size: 16 }
                                span { "请核对下面的报告。报告包含应用版本、系统信息、诊断事件和你填写的描述。请确认描述中没有私人信息。" }
                            }
                            pre { class: "p-log-box", "{diag_preview}" }
                            div { class: "p-inline-actions",
                                button {
                                    r#type: "button",
                                    class: "p-btn p-secondary",
                                    disabled: diag_busy,
                                    onclick: move |_| {
                                        let mut st = state.write();
                                        st.diag_confirm_open = false;
                                        st.diag_preview.clear();
                                    },
                                    "取消"
                                }
                                button {
                                    r#type: "button",
                                    class: "p-btn p-primary",
                                    disabled: diag_busy,
                                    onclick: move |_| {
                                        let (preview, tx) = {
                                            let mut st = state.write();
                                            if !st.diag_confirm_open || st.diag_busy {
                                                return;
                                            }
                                            st.diag_confirm_open = false;
                                            st.diag_busy = true;
                                            (std::mem::take(&mut st.diag_preview), st.tx.clone())
                                        };
                                        std::thread::spawn(move || {
                                            let res = settings::upload_diagnostics(&preview);
                                            let _ = tx.send(UiEvent::DiagnosticsUploaded(res));
                                        });
                                    },
                                    Icon { kind: IconKind::Upload, size: 15 }
                                    span { "允许并上传" }
                                }
                            }
                        }
                        if !diag_res.is_empty() {
                            p { class: "p-note", "{diag_res}" }
                        }
                    }
                },
                SettingsTab::Updates => rsx! {
                    section { class: "p-modal-group",
                        div { class: "p-modal-group-title", "整包版本信息与统一增量更新" }
                        div { class: "p-banner",
                            span { class: "p-dot online" }
                            span { "当前 PiuLink 版本：{ver_label}（控制端与被控端整包统一更新）" }
                        }
                        p { class: "p-note", "PiuLink 采用整包统一分发，不再区分控制端与被控端安装包；自动复用本地已有组件进行增量更新下载。" }
                        if !upd_status.is_empty() {
                            div { class: "p-banner",
                                Icon { kind: IconKind::CircleCheck, size: 16 }
                                span { "{upd_status}" }
                            }
                        }
                        div { class: "p-inline-actions",
                            if let Some(installer) = prepared_update.clone() {
                                button {
                                    r#type: "button",
                                    class: "p-btn p-primary",
                                    disabled: upd_busy,
                                    onclick: move |_| {
                                        let installer = installer.clone();
                                        let tx = state.read().tx.clone();
                                        state.write().update_busy = true;
                                        state.write().update_status = "正在重新校验安装包…".into();
                                        std::thread::spawn(move || {
                                            let _sta = UrlShellSta(unsafe {
                                                CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok()
                                            });
                                            let _ = tx.send(UiEvent::UpdateOpened(installer.open_verified()));
                                        });
                                    },
                                    "立即安装"
                                }
                            }
                            button {
                                r#type: "button",
                                class: if prepared_update.is_some() { "p-btn p-secondary" } else { "p-btn p-primary" },
                                disabled: upd_busy,
                                onclick: move |_| {
                                    state.write().update_busy = true;
                                    let exe = exe_upd.clone();
                                    let tx = state.read().tx.clone();
                                    std::thread::spawn(move || {
                                        let cancel = AtomicBool::new(false);
                                        let res = settings::check_for_update(&exe, &cancel);
                                        let _ = tx.send(UiEvent::UpdateChecked(res));
                                    });
                                },
                                if upd_busy { "检查中…" } else { "检查更新" }
                            }
                            if let Some(rel) = upd_rel {
                                if prepared_update.is_none() {
                                    button {
                                        r#type: "button",
                                        class: "p-btn p-secondary",
                                        disabled: upd_busy,
                                        onclick: move |_| {
                                            state.write().update_busy = true;
                                            let exe = exe_dl.clone();
                                            let rel_c = rel.clone();
                                            let tx = state.read().tx.clone();
                                            std::thread::spawn(move || {
                                                let cancel = AtomicBool::new(false);
                                                let res = settings::prepare_update(&exe, &rel_c, &cancel).map(|prep| {
                                                    let msg = format!(
                                                        "更新包已校验就绪（复用 {:.1} MB / 下载 {:.1} MB），点击「立即安装」开始升级。",
                                                        prep.reused as f64 / 1_048_576.0,
                                                        prep.downloaded as f64 / 1_048_576.0,
                                                    );
                                                    (msg, prep)
                                                });
                                                let _ = tx.send(UiEvent::UpdatePrepared(res));
                                            });
                                        },
                                        "下载增量更新"
                                    }
                                }
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary",
                                onclick: move |_| open_external_url(URL_OFFICIAL_DOWNLOAD),
                                "前往官网下载"
                            }
                        }
                    }
                },
                SettingsTab::Community => rsx! {
                    CommunitySections {}
                    section { class: "p-modal-group",
                        div { class: "p-about-hero",
                            span { class: "p-note", style: "margin-top: 0;", "PiuLink v{ver_label} · 开源免费远程桌面与游戏串流" }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary",
                                onclick: move |_| { state.write().navigate_to_modal(ModalKind::About); },
                                "关于 PiuLink"
                            }
                        }
                    }
                },
                }
                }
        }
        if tab == SettingsTab::Stream {
            div { class: "p-modal-foot",
                if streaming_selected || reconfiguring {
                    button {
                        r#type: "button",
                        class: "p-btn p-primary",
                        disabled: !can_reconfigure,
                        onclick: move |_| {
                            apply_active_stream_reconfigure(state);
                        },
                        if reconfiguring { "正在应用并重连…" } else { "应用并重连" }
                    }
                } else {
                    button {
                        r#type: "button",
                        class: "p-btn p-primary",
                        disabled: busy,
                        onclick: move |_| {
                            let (stgs_save, disp_save) = {
                                let st = state.read();
                                (st.draft_settings.clone(), st.draft_display.clone())
                            };
                            let default_res = crate::devices::save_default_stream_settings(&stgs_save);
                            if !dev_id.is_empty() {
                                spawn_action(
                                    state,
                                    Action::Configure(dev_id.clone(), stgs_save, disp_save),
                                    "正在保存串流设置…",
                                );
                            } else {
                                match default_res {
                                    Ok(()) => announce(state, "默认串流设置已保存"),
                                    Err(err) => announce(state, format!("保存失败：{err}")),
                                }
                            }
                        },
                        "保存并应用"
                    }
                }
            }
        }
    }
}

#[component]
fn LocalPasswordField(mut state: Signal<MatteUiState>) -> Element {
    let mut shown = use_signal(|| None::<Zeroizing<String>>);
    let mut pending = use_signal(|| false);
    let cancelled = use_hook(|| Arc::new(AtomicBool::new(false)));
    let on_exit = cancelled.clone();
    use_drop(move || on_exit.store(true, Ordering::Release));

    let mut request = move |copy: bool| {
        if *pending.peek() { return; }
        pending.set(true);
        let exe = state.peek().exe_path.clone();
        let stop = cancelled.clone();
        let worker_stop = stop.clone();
        spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                settings::reveal_local_password(&exe, &worker_stop)
            }).await;
            if stop.load(Ordering::Acquire) { return; }
            pending.set(false);
            match result {
                Ok(Ok(password)) if copy => {
                    let message = if copy_text(password.as_str()) {
                        "已复制本机连接密码"
                    } else {
                        "无法写入系统剪贴板"
                    };
                    announce(state, message);
                }
                Ok(Ok(password)) => shown.set(Some(password)),
                Ok(Err(error)) => {
                    let localized = localize_host_error(&error, current_ui_locale(&state.read()));
                    announce(state, localized);
                }
                Err(_) => announce(state, "无法向本机接收组件请求连接密码"),
            }
        });
    };
    let mut show = request.clone();
    let visible = shown.read().is_some();
    let display = shown.read().as_ref().map(|p| p.as_str().to_owned()).unwrap_or_else(|| "●●●●●●".into());
    rsx! {
        label { class: "p-form-field", "当前连接密码" }
        div { class: "p-inline-actions", style: "margin-top: 0; align-items: center;",
            input { class: "p-field", style: "flex: 1; min-width: 180px;", readonly: true, value: "{display}" }
            button {
                r#type: "button", class: "p-btn p-secondary", disabled: *pending.read(),
                onclick: move |_| { if visible { shown.set(None); } else { show(false); } },
                if visible { "隐藏" } else { "显示" }
            }
            button {
                r#type: "button", class: "p-btn p-secondary", disabled: *pending.read(),
                onclick: move |_| request(true), "复制"
            }
        }
    }
}

fn render_host_settings_body(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let exe_path = s.exe_path.clone();
    let tx = s.tx.clone();
    let host = s.local_host.clone();
    let host_tab = s.host_tab;
    let host_tab_gen = s.tab_transition_gen;
    let host_langs = s.host_languages.clone();
    let audio_exclude_input = s.host_audio_exclude_input.clone();
    let engine_cfg = s.host_engine_cfg.clone();
    let engine_fec_input = s.host_engine_fec_input.clone();
    let engine_ping_input = s.host_engine_ping_input.clone();
    let engine_err = s.host_engine_error.clone();
    let file_inbox_input = if s.host_file_inbox_dirty || !s.host_file_inbox_input.is_empty() {
        s.host_file_inbox_input.clone()
    } else {
        host.file_inbox.clone()
    };
    let file_inbox_err = s.host_file_inbox_error.clone();
    let skill_export_busy = s.skill_export_busy;
    let busy = s.local_host_busy;
    let new_pwd = s.host_new_pwd_input.clone();
    let pwd_err = s.host_pwd_error.clone();
    let action_pwd = s.host_action_pwd_input.clone();
    let host_port_custom = s.host_port_custom_enabled;
    let public_rev = s.public_toggle_rev;
    let port_rev = s.host_port_toggle_rev;
    let host_port_input = s.host_port_input.clone();
    let host_port_err = s.host_port_error.clone();
    drop(s);

    let exe_pwd = exe_path.clone();
    let exe_pub = exe_path.clone();
    let exe_port_reset = exe_path.clone();
    let exe_port_save = exe_path.clone();
    let tx_pwd = tx.clone();
    let tx_pub = tx.clone();
    let tx_port_reset = tx.clone();
    let tx_port_save = tx;

    let addr_text = if host.addresses.is_empty() {
        "局域网自动获取".to_string()
    } else {
        host.addresses.join(" · ")
    };

    rsx! {
        div { class: "p-tabs",
            button {
                r#type: "button",
                "data-act": "host-tab-security",
                class: if host_tab == HostSettingsTab::Security { "p-tab is-active" } else { "p-tab" },
                onclick: move |_| { state.write().set_host_tab(HostSettingsTab::Security); },
                "概览与安全"
            }
            button {
                r#type: "button",
                "data-act": "host-tab-video",
                class: if host_tab == HostSettingsTab::VideoEncoder { "p-tab is-active" } else { "p-tab" },
                onclick: move |_| { state.write().set_host_tab(HostSettingsTab::VideoEncoder); },
                "视频与编码"
            }
            button {
                r#type: "button",
                "data-act": "host-tab-display",
                class: if host_tab == HostSettingsTab::DisplayRuntime { "p-tab is-active" } else { "p-tab" },
                onclick: move |_| { state.write().set_host_tab(HostSettingsTab::DisplayRuntime); },
                "显示与音频"
            }
            button {
                r#type: "button",
                "data-act": "host-tab-network",
                class: if host_tab == HostSettingsTab::Network { "p-tab is-active" } else { "p-tab" },
                onclick: move |_| { state.write().set_host_tab(HostSettingsTab::Network); },
                "网络与传输"
            }
            button {
                r#type: "button",
                "data-act": "host-tab-files",
                class: if host_tab == HostSettingsTab::FilesService { "p-tab is-active" } else { "p-tab" },
                onclick: move |_| {
                    state.write().set_host_tab(HostSettingsTab::FilesService);
                    spawn_load_host_languages(state);
                },
                "文件与服务"
            }
        }

        div {
            key: "host-tab-{host_tab_gen}",
            class: "pl-tab-panel p-host-bento-grid",
            match host_tab {
            HostSettingsTab::Security => rsx! {
                { render_host_overview_bento(state) }

                section { class: "p-modal-group",
                    div { class: "p-modal-group-title", "输入权限、UIPI 主动保护与锁屏自解" }
                    p { class: "p-note", style: "margin-top: 0;",
                        "串流控制端操作管理员权限窗口（如任务管理器、UAC 弹窗）时，被控端会自动执行 UIPI 权限探测并上报拦截状态。若需无缝控制特权窗口，请确保 PiuLink 被控端以系统服务模式运行。"
                    }
                    div { class: "p-setting-row",
                        span {
                            "UIPI 特权窗口输入保护"
                            small {
                                if host.ready {
                                    "本机被控服务在线 · 主动探测 UAC / 管理员窗口拦截状态"
                                } else {
                                    "等待本机被控服务就绪后自动检测"
                                }
                            }
                        }
                        span {
                            class: if host.ready { "p-badge" } else { "p-badge p-badge-warn" },
                            if host.ready { "已启用" } else { "未就绪" }
                        }
                    }
                    div { class: "p-setting-row",
                        span {
                            "锁屏自动唤醒与解锁通道"
                            small {
                                if host.ready && host.companion_listening {
                                    "伴随通道 (48011) 已监听 · 支持控制端携带凭据自动解锁锁屏会话"
                                } else {
                                    "伴随通道未监听 · 请先启动本机被控服务以支持远程锁屏解锁"
                                }
                            }
                        }
                        span {
                            class: if host.ready && host.companion_listening { "p-badge" } else { "p-badge p-badge-warn" },
                            if host.ready && host.companion_listening { "就绪" } else { "待机" }
                        }
                    }
                    div { class: "p-inline-actions", style: "margin-top: 8px;",
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            disabled: busy || !host.installed,
                            onclick: move |_| {
                                spawn_refresh_host_all(state);
                                announce(state, "已刷新本机被控服务与 UIPI 提权状态");
                            },
                            "刷新服务与提权状态"
                        }
                    }
                }
            },
            HostSettingsTab::VideoEncoder => rsx! {
                section { class: "p-modal-group",
                    div { class: "p-modal-group-title", "核心采集与编解码" }
                    p { class: "p-note", style: "margin-top: 0;",
                        "直接读写 Rust 串流引擎配置 (sunshine.conf)，保留端口与进程排除等其他选项，修改后重启引擎生效。"
                    }
                    label { class: "p-setting-row",
                        span {
                            "画面采集方式"
                            small { "默认自动选择最佳采集后端" }
                        }
                        select {
                            class: "p-field",
                            "data-act": "host-engine-capture",
                            value: "{engine_cfg.capture}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.capture = e.value();
                            },
                            option { value: "", selected: engine_cfg.capture.is_empty(), "自动 (推荐)" }
                            option { value: "wgc", selected: engine_cfg.capture == "wgc", "WGC (Windows Graphics Capture)" }
                            option { value: "ddx", selected: engine_cfg.capture == "ddx", "DDX (Desktop Duplication)" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "视频编码器"
                            small { "指定硬件或软件编码后端" }
                        }
                        select {
                            class: "p-field",
                            "data-act": "host-engine-encoder",
                            value: "{engine_cfg.encoder}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.encoder = e.value();
                            },
                            option { value: "", selected: engine_cfg.encoder.is_empty(), "自动检测" }
                            option { value: "nvenc", selected: engine_cfg.encoder == "nvenc", "NVIDIA NVENC" }
                            option { value: "amdvce", selected: engine_cfg.encoder == "amdvce", "AMD AMF / VCE" }
                            option { value: "quicksync", selected: engine_cfg.encoder == "quicksync", "Intel QuickSync" }
                            option { value: "software", selected: engine_cfg.encoder == "software", "软件编码 (CPU)" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "HEVC (H.265) 模式"
                            small { "控制是否向客户端通告或启用 HEVC" }
                        }
                        select {
                            class: "p-field",
                            "data-act": "host-engine-hevc",
                            value: "{engine_cfg.hevc_mode}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.hevc_mode = e.value();
                            },
                            option { value: "", selected: engine_cfg.hevc_mode.is_empty(), "自动" }
                            option { value: "0", selected: engine_cfg.hevc_mode == "0", "0 · 禁用" }
                            option { value: "1", selected: engine_cfg.hevc_mode == "1", "1 · 仅通告" }
                            option { value: "2", selected: engine_cfg.hevc_mode == "2", "2 · 启用 (含 HDR)" }
                            option { value: "3", selected: engine_cfg.hevc_mode == "3", "3 · 强制启用" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "AV1 编码模式"
                            small { "新一代高压缩率编码，需 GPU 硬件支持" }
                        }
                        select {
                            class: "p-field",
                            "data-act": "host-engine-av1",
                            value: "{engine_cfg.av1_mode}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.av1_mode = e.value();
                            },
                            option { value: "", selected: engine_cfg.av1_mode.is_empty(), "自动" }
                            option { value: "0", selected: engine_cfg.av1_mode == "0", "0 · 禁用" }
                            option { value: "1", selected: engine_cfg.av1_mode == "1", "1 · 仅通告" }
                            option { value: "2", selected: engine_cfg.av1_mode == "2", "2 · 启用 (含 HDR)" }
                            option { value: "3", selected: engine_cfg.av1_mode == "3", "3 · 强制启用" }
                        }
                    }
                    label { class: "p-form-field", "指定显卡适配器名称（可选）" }
                    input {
                        class: "p-field",
                        r#type: "text",
                        placeholder: "留空自动选择主显卡，例如 NVIDIA GeForce RTX 5090 D",
                        value: "{engine_cfg.adapter_name}",
                        oninput: move |e| {
                            state.write().host_engine_cfg.adapter_name = e.value();
                        },
                    }
                    label { class: "p-form-field", "指定输出显示器名称 / GUID（可选）" }
                    input {
                        class: "p-field",
                        r#type: "text",
                        placeholder: "留空自动选择主显示器，例如 \\\\.\\DISPLAY1 或 GUID",
                        value: "{engine_cfg.output_name}",
                        oninput: move |e| {
                            state.write().host_engine_cfg.output_name = e.value();
                        },
                    }
                }

                section { class: "p-modal-group",
                    div { class: "p-modal-group-title", "硬件编码器高级调优" }
                    label { class: "p-setting-row",
                        span {
                            "NVENC 预设 (P1–P7)"
                            small { "P1 最低延迟，P7 最高画质（默认自动）" }
                        }
                        select {
                            class: "p-field",
                            value: "{engine_cfg.nvenc_preset}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.nvenc_preset = e.value();
                            },
                            option { value: "", selected: engine_cfg.nvenc_preset.is_empty(), "自动" }
                            option { value: "1", selected: engine_cfg.nvenc_preset == "1", "P1 · 极速最低延迟" }
                            option { value: "2", selected: engine_cfg.nvenc_preset == "2", "P2 · 更快" }
                            option { value: "3", selected: engine_cfg.nvenc_preset == "3", "P3 · 快速" }
                            option { value: "4", selected: engine_cfg.nvenc_preset == "4", "P4 · 均衡" }
                            option { value: "5", selected: engine_cfg.nvenc_preset == "5", "P5 · 偏画质" }
                            option { value: "6", selected: engine_cfg.nvenc_preset == "6", "P6 · 高画质" }
                            option { value: "7", selected: engine_cfg.nvenc_preset == "7", "P7 · 最高画质" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "NVENC 两遍编码 (Two-Pass)"
                            small { "提升复杂动态场景码率分配精度" }
                        }
                        select {
                            class: "p-field",
                            value: "{engine_cfg.nvenc_twopass}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.nvenc_twopass = e.value();
                            },
                            option { value: "", selected: engine_cfg.nvenc_twopass.is_empty(), "自动" }
                            option { value: "disabled", selected: engine_cfg.nvenc_twopass == "disabled", "禁用" }
                            option { value: "quarter_res", selected: engine_cfg.nvenc_twopass == "quarter_res", "四分之一分辨率 (推荐)" }
                            option { value: "full_res", selected: engine_cfg.nvenc_twopass == "full_res", "全分辨率" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "NVENC 分片编码 (Split Encode)"
                            small { "双 NVENC 芯片并行编码高分辨率画面" }
                        }
                        select {
                            class: "p-field",
                            value: "{engine_cfg.nvenc_split_encode}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.nvenc_split_encode = e.value();
                            },
                            option { value: "", selected: engine_cfg.nvenc_split_encode.is_empty(), "自动" }
                            option { value: "driver_decides", selected: engine_cfg.nvenc_split_encode == "driver_decides", "由驱动决定" }
                            option { value: "enabled", selected: engine_cfg.nvenc_split_encode == "enabled", "启用" }
                            option { value: "disabled", selected: engine_cfg.nvenc_split_encode == "disabled", "禁用" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "NVENC HAGS 实时优先"
                            small { "开启硬件加速 GPU 调度下的高优先级编码队列" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            checked: engine_cfg.nvenc_realtime_hags,
                            onchange: move |e| {
                                state.write().host_engine_cfg.nvenc_realtime_hags = e.checked();
                            },
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "AMD AMF 画质策略"
                            small { "仅在使用 AMD 显卡编码时生效" }
                        }
                        select {
                            class: "p-field",
                            value: "{engine_cfg.amd_quality}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.amd_quality = e.value();
                            },
                            option { value: "", selected: engine_cfg.amd_quality.is_empty(), "自动" }
                            option { value: "balanced", selected: engine_cfg.amd_quality == "balanced", "均衡 (balanced)" }
                            option { value: "quality", selected: engine_cfg.amd_quality == "quality", "画质优先 (quality)" }
                            option { value: "speed", selected: engine_cfg.amd_quality == "speed", "速度优先 (speed)" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "AMD AMF 延迟模式"
                            small { "串流推荐使用超低延迟" }
                        }
                        select {
                            class: "p-field",
                            value: "{engine_cfg.amd_usage}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.amd_usage = e.value();
                            },
                            option { value: "", selected: engine_cfg.amd_usage.is_empty(), "自动" }
                            option { value: "ultralowlatency", selected: engine_cfg.amd_usage == "ultralowlatency", "超低延迟 (ultralowlatency)" }
                            option { value: "lowlatency", selected: engine_cfg.amd_usage == "lowlatency", "低延迟 (lowlatency)" }
                            option { value: "lowlatency_high_quality", selected: engine_cfg.amd_usage == "lowlatency_high_quality", "低延迟高画质" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "AMD AMF 码率控制"
                            small { "控制码率波动与缓冲策略" }
                        }
                        select {
                            class: "p-field",
                            value: "{engine_cfg.amd_rc}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.amd_rc = e.value();
                            },
                            option { value: "", selected: engine_cfg.amd_rc.is_empty(), "自动" }
                            option { value: "vbr_latency", selected: engine_cfg.amd_rc == "vbr_latency", "VBR 延迟优先" }
                            option { value: "cbr", selected: engine_cfg.amd_rc == "cbr", "CBR 恒定码率" }
                            option { value: "cqp", selected: engine_cfg.amd_rc == "cqp", "CQP 恒定量化" }
                            option { value: "vbr_peak", selected: engine_cfg.amd_rc == "vbr_peak", "VBR 峰值受限" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "Intel QSV 预设"
                            small { "Intel 核显 / 锐炫编码速度与压缩率平衡" }
                        }
                        select {
                            class: "p-field",
                            value: "{engine_cfg.qsv_preset}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.qsv_preset = e.value();
                            },
                            option { value: "", selected: engine_cfg.qsv_preset.is_empty(), "自动" }
                            option { value: "veryfast", selected: engine_cfg.qsv_preset == "veryfast", "veryfast" }
                            option { value: "faster", selected: engine_cfg.qsv_preset == "faster", "faster" }
                            option { value: "fast", selected: engine_cfg.qsv_preset == "fast", "fast" }
                            option { value: "medium", selected: engine_cfg.qsv_preset == "medium", "medium" }
                            option { value: "slow", selected: engine_cfg.qsv_preset == "slow", "slow" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "软件编码 (CPU) 预设"
                            small { "回退 CPU 编码时使用" }
                        }
                        select {
                            class: "p-field",
                            value: "{engine_cfg.sw_preset}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.sw_preset = e.value();
                            },
                            option { value: "", selected: engine_cfg.sw_preset.is_empty(), "自动" }
                            option { value: "ultrafast", selected: engine_cfg.sw_preset == "ultrafast", "ultrafast" }
                            option { value: "veryfast", selected: engine_cfg.sw_preset == "veryfast", "veryfast" }
                            option { value: "faster", selected: engine_cfg.sw_preset == "faster", "faster" }
                            option { value: "fast", selected: engine_cfg.sw_preset == "fast", "fast" }
                            option { value: "medium", selected: engine_cfg.sw_preset == "medium", "medium" }
                        }
                    }
                    if !engine_err.is_empty() {
                        p { class: "p-form-error", "{engine_err}" }
                    }
                    div { class: "p-inline-actions", style: "margin-top: 10px;",
                        button {
                            r#type: "button",
                            class: "p-btn p-primary",
                            "data-act": "host-save-engine-video",
                            onclick: move |_| {
                                let cfg = state.read().host_engine_cfg.clone();
                                match settings::save_host_engine_config(&cfg) {
                                    Ok(()) => {
                                        state.write().host_engine_error.clear();
                                        announce(state, "编码配置已保存至 sunshine.conf");
                                    }
                                    Err(err) => {
                                        state.write().host_engine_error = err.clone();
                                        announce(state, format!("保存失败：{err}"));
                                    }
                                }
                            },
                            "保存编码配置"
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            "data-act": "host-save-restart-engine",
                            disabled: busy || !host.installed,
                            onclick: move |_| {
                                let cfg = state.read().host_engine_cfg.clone();
                                match settings::save_host_engine_config(&cfg) {
                                    Ok(()) => {
                                        state.write().host_engine_error.clear();
                                        spawn_restart_host_engine(state, "编码配置已保存，正在重启串流引擎");
                                    }
                                    Err(err) => {
                                        state.write().host_engine_error = err.clone();
                                        announce(state, format!("保存失败：{err}"));
                                    }
                                }
                            },
                            "保存并重启引擎"
                        }
                    }
                }
            },
            HostSettingsTab::DisplayRuntime => rsx! {
                section { class: "p-modal-group",
                    div { class: "p-modal-group-title", "启动行为与会话保护" }
                    label { class: "p-setting-row",
                        span {
                            "开机自动就绪"
                            small { "登录 Windows 后自动在后台准备被控服务" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            disabled: busy || !host.ready,
                            checked: host.auto_start,
                            onchange: move |e| {
                                spawn_host_pref(state, "autoStart", e.checked(), "已更新开机自启设置");
                            },
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "静默驻留托盘"
                            small { "启动时不自动弹出被控端窗口" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            disabled: busy || !host.ready,
                            checked: host.silent_start,
                            onchange: move |e| {
                                spawn_host_pref(state, "silentStart", e.checked(), "已更新静默托盘设置");
                            },
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "离线窗口自动归位"
                            small { "断开虚拟屏或副屏时自动把应用窗口移回主桌面" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            disabled: busy || !host.ready,
                            checked: host.recover_windows,
                            onchange: move |e| {
                                spawn_host_pref(state, "recoverWindows", e.checked(), "已更新窗口归位设置");
                            },
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "残留会话自动守护"
                            small { "客户端异常断连后自动清理编码器与会话占用" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            disabled: busy || !host.ready,
                            checked: host.session_guardian,
                            onchange: move |e| {
                                spawn_host_pref(state, "sessionGuardian", e.checked(), "已更新会话守护设置");
                            },
                        }
                    }
                }

                section { class: "p-modal-group",
                    div { class: "p-modal-group-title", "超级隐私虚拟屏 (MttVDD) 与桌面修复" }
                    p { class: "p-note", style: "margin-top: 0;",
                        "状态：{host.vdd_status}。因微软尚未签发 WHQL 目录签名，整合安装包不强制静默写入未经签名验证的虚拟显示驱动；你可下方一键安装或启用。"
                    }
                    label { class: "p-setting-row",
                        span {
                            "独占虚拟屏（超级屏）策略"
                            small { "串流时优先切至虚拟屏并临时屏蔽物理显示器输出" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            disabled: busy || !host.ready,
                            checked: host.vdd_enabled,
                            onchange: move |e| {
                                spawn_host_pref(state, "exclusiveDisplay", e.checked(), "已更新独占虚拟屏策略");
                            },
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "智能显示切换与窗口迁移"
                            small { "进入虚拟屏时自动将活动窗口迁移至虚拟屏，断开后自动归位" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            disabled: busy || !host.ready,
                            checked: host.recover_windows,
                            onchange: move |e| {
                                spawn_host_pref(state, "smartDisplay", e.checked(), "已更新智能显示切换策略");
                            },
                        }
                    }
                    div { class: "p-inline-actions", style: "margin-top: 8px;",
                        if host.vdd_installed {
                            button {
                                r#type: "button",
                                class: if host.vdd_enabled { "p-btn p-secondary" } else { "p-btn p-primary" },
                                disabled: busy || !host.ready,
                                onclick: move |_| {
                                    let act = if host.vdd_enabled { "disableVdd" } else { "createVdd" };
                                    let msg = if host.vdd_enabled { "已关闭超级隐私虚拟屏" } else { "已创建超级隐私虚拟屏" };
                                    spawn_host_action(state, act, msg);
                                },
                                if host.vdd_enabled { "关闭虚拟屏" } else { "创建虚拟屏" }
                            }
                        } else {
                            button {
                                r#type: "button",
                                class: "p-btn p-primary",
                                disabled: busy || !host.ready,
                                onclick: move |_| { spawn_host_action(state, "wingetVdd", "已打开 winget 安装虚拟屏驱动"); },
                                "一键安装 VDD (winget)"
                            }
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            disabled: busy || !host.ready,
                            onclick: move |_| { spawn_host_action(state, "openVddReleases", "已打开官方 MttVDD 下载页"); },
                            "官方驱动页"
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            disabled: busy || !host.ready,
                            onclick: move |_| { spawn_host_action(state, "recoverWindows", "已将屏幕外窗口移回主桌面"); },
                            "找回窗口"
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            disabled: busy || !host.ready,
                            onclick: move |_| { spawn_host_action(state, "repairDesktop", "已执行桌面布局修复"); },
                            "修复桌面拓扑"
                        }
                        if host.active_stream_count > 0 {
                            button {
                                r#type: "button",
                                class: "p-btn p-danger",
                                disabled: busy || !host.ready,
                                onclick: move |_| { spawn_host_action(state, "disconnectStream", "已断开当前远端串流会话"); },
                                "断开当前串流"
                            }
                        }
                    }
                }

                section { class: "p-modal-group p-bento-span-2",
                    div { class: "p-modal-group-title", "串流音频与虚拟外设" }
                    label { class: "p-setting-row",
                        span {
                            "启用串流音频采集 (stream_audio)"
                            small { "关闭后仅串流画面，不采集并回传被控端系统声音" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            "data-act": "host-engine-stream-audio",
                            checked: engine_cfg.stream_audio,
                            onchange: move |e| {
                                let checked = e.checked();
                                state.write().host_engine_cfg.stream_audio = checked;
                                let cfg = state.read().host_engine_cfg.clone();
                                match settings::save_host_engine_config(&cfg) {
                                    Ok(()) => announce(
                                        state,
                                        if checked { "已开启串流音频采集" } else { "已关闭串流音频采集" },
                                    ),
                                    Err(err) => announce(state, format!("保存失败：{err}")),
                                }
                            },
                        }
                    }
                    label { class: "p-form-field", "声音屏蔽（按进程排除语音回声）" }
                    p { class: "p-note", style: "margin-top: 0;",
                        "多个进程名用逗号分隔。只有一个目标进程树运行时，主机会从串流音频中排除它；多个独立目标同时运行或排除录音无法启动时暂时静音，条件恢复后自动继续。"
                    }
                    input {
                        class: "p-field",
                        r#type: "text",
                        placeholder: "例如：QQ.exe, WeChat.exe, Discord.exe, KOOK.exe",
                        value: "{audio_exclude_input}",
                        oninput: move |e| {
                            state.write().host_audio_exclude_input = e.value();
                        },
                    }
                    div { class: "p-inline-actions", style: "margin-top: 8px; flex-wrap: wrap;",
                        for preset in ["QQ.exe", "WeChat.exe", "Discord.exe", "KOOK.exe"] {
                            button {
                                r#type: "button",
                                class: "p-btn p-ghost",
                                onclick: move |_| {
                                    let mut st = state.write();
                                    let mut items: Vec<String> = st
                                        .host_audio_exclude_input
                                        .split([',', ';', '\n'])
                                        .map(|s| s.trim().to_string())
                                        .filter(|s| !s.is_empty())
                                        .collect();
                                    if let Some(pos) = items.iter().position(|x| x.eq_ignore_ascii_case(preset)) {
                                        items.remove(pos);
                                    } else {
                                        items.push(preset.to_string());
                                    }
                                    st.host_audio_exclude_input = items.join(", ");
                                },
                                "+ {preset}"
                            }
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-primary",
                            onclick: move |_| {
                                let val = state.read().host_audio_exclude_input.clone();
                                match save_audio_exclude_processes(&val) {
                                    Ok(()) => announce(state, "声音屏蔽进程已保存（串流中自动生效）"),
                                    Err(err) => announce(state, format!("保存失败：{err}")),
                                }
                            },
                            "保存屏蔽列表"
                        }
                    }
                    div { class: "p-setting-row", style: "margin-top: 8px;",
                        span {
                            "虚拟麦克风 (PiuLinkMic · WASAPI)"
                            small { "状态：{host.mic_status}。安装后可在远端通话中直接回传控制端语音。" }
                        }
                        div { class: "p-inline-actions", style: "margin-top: 0;",
                            if host.mic_has_package && !host.mic_ready {
                                button {
                                    r#type: "button",
                                    class: "p-btn p-primary",
                                    disabled: busy || !host.ready,
                                    onclick: move |_| { spawn_host_action(state, "installMic", "已完成虚拟麦克风安装"); },
                                    "安装 PiuLinkMic"
                                }
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary",
                                disabled: busy || !host.ready,
                                onclick: move |_| { spawn_host_action(state, "openSoundSettings", "已打开 Windows 声音设置"); },
                                "Windows 声音设置"
                            }
                        }
                    }
                    div { class: "p-setting-row",
                        span {
                            "ViGEmBus 虚拟游戏手柄驱动"
                            small { "用于将远端 Xbox / DualShock 手柄输入透传至本机游戏" }
                        }
                        span {
                            class: if host.ready { "p-badge" } else { "p-badge p-badge-warn" },
                            if host.ready { "ViGEm 就绪" } else { "等待服务" }
                        }
                    }
                }
            },
            HostSettingsTab::Network => rsx! {
                section { class: "p-modal-group",
                    div { class: "p-modal-group-title", "本机网络、公网直连与被控端口" }
                    p { class: "p-note", style: "margin-top: 0;", "局域网 IP：{addr_text}" }
                    p { class: "p-note", style: "margin-top: 4px;",
                        if let Some(ip) = host.tailscale_ip.as_deref().filter(|_| host.tailscale_ready) {
                            "Tailscale 私有组网已连接：{ip}"
                        } else {
                            "Tailscale 未连接或未安装（跨网自动通过 P2P 打洞直连）。"
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "允许公网直连"
                            small { "允许从其他网络发起 P2P 或公网连接请求" }
                        }
                        for _k in [format!("{public_rev}-{}", host.public_enabled)] {
                            {
                                let exe_pub = exe_pub.clone();
                                let tx_pub = tx_pub.clone();
                                rsx! {
                                    input {
                                        key: "{_k}",
                                        class: "p-switch",
                                        r#type: "checkbox",
                                        disabled: busy || !host.ready,
                                        checked: host.public_enabled,
                                        onchange: move |e| {
                                            let desired = e.checked();
                                            if desired && !host.has_password {
                                                prompt_set_host_password_first(state, false);
                                                return;
                                            }
                                            let pwd = effective_host_action_password(&state.read());
                                            state.write().local_host_busy = true;
                                            let exe = exe_pub.clone();
                                            let tx = tx_pub.clone();
                                            std::thread::spawn(move || {
                                                let stop = AtomicBool::new(false);
                                                let pwd_opt = if pwd.is_empty() { None } else { Some(pwd.as_str()) };
                                                let result = settings::set_local_public(&exe, desired, pwd_opt, &stop);
                                                let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                                    kind: HostUpdateKind::Public,
                                                    result,
                                                    notice: if desired { "已开启公网直连" } else { "已关闭公网直连" },
                                                    clear_passwords: false,
                                                });
                                            });
                                        },
                                    }
                                }
                            }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "启用高级自定义被控端口"
                            small { "默认端口 {crate::devices::DEFAULT_PORT}，修改后会重启本机串流服务" }
                        }
                        for _k in [format!("{port_rev}-{host_port_custom}")] {
                            {
                                let exe_port_reset = exe_port_reset.clone();
                                let tx_port_reset = tx_port_reset.clone();
                                rsx! {
                                    input {
                                        key: "{_k}",
                                        class: "p-switch",
                                        r#type: "checkbox",
                                        disabled: busy || !host.ready,
                                        checked: host_port_custom,
                                        onchange: move |e| {
                                            let on = e.checked();
                                            if !on {
                                                let pwd = effective_host_action_password(&state.read());
                                                {
                                                    let mut st = state.write();
                                                    st.host_port_custom_enabled = false;
                                                    st.host_port_dirty = true;
                                                    st.host_port_error.clear();
                                                    st.local_host_busy = true;
                                                }
                                                let exe = exe_port_reset.clone();
                                                let tx = tx_port_reset.clone();
                                                std::thread::spawn(move || {
                                                    let stop = AtomicBool::new(false);
                                                    let pwd_opt = if pwd.is_empty() { None } else { Some(pwd.as_str()) };
                                                    let result = settings::set_local_host_port(&exe, None, pwd_opt, &stop);
                                                    let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                                        kind: HostUpdateKind::Port,
                                                        result,
                                                        notice: "已恢复默认被控端口，正在重启串流服务",
                                                        clear_passwords: false,
                                                    });
                                                });
                                            } else {
                                                let mut st = state.write();
                                                st.host_port_custom_enabled = true;
                                                st.host_port_dirty = true;
                                                st.host_port_error.clear();
                                            }
                                        },
                                    }
                                }
                            }
                        }
                    }
                    if host_port_custom {
                        div { class: "p-port-row",
                            input {
                                class: "p-field",
                                placeholder: "{crate::devices::DEFAULT_PORT}",
                                value: "{host_port_input}",
                                oninput: move |e| {
                                    let mut st = state.write();
                                    st.host_port_input = e.value();
                                    st.host_port_dirty = true;
                                    st.host_port_error.clear();
                                },
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary",
                                disabled: busy || !host.ready,
                                onclick: move |_| {
                                    let (raw, pwd) = {
                                        let st = state.read();
                                        (
                                            st.host_port_input.trim().to_string(),
                                            effective_host_action_password(&st),
                                        )
                                    };
                                    let Ok(port) = raw.parse::<u16>() else {
                                        state.write().host_port_error = "请输入有效的数字端口。".to_string();
                                        return;
                                    };
                                    if !is_valid_host_base_port(port) {
                                        state.write().host_port_error = format!(
                                            "被控端口须在 {} 到 {} 之间，且派生端口不能与保留端口 48011-48013 冲突。",
                                            crate::devices::MIN_CUSTOM_PORT,
                                            crate::devices::MAX_CUSTOM_PORT
                                        );
                                        return;
                                    }
                                    state.write().local_host_busy = true;
                                    let exe = exe_port_save.clone();
                                    let tx = tx_port_save.clone();
                                    std::thread::spawn(move || {
                                        let stop = AtomicBool::new(false);
                                        let pwd_opt = if pwd.is_empty() { None } else { Some(pwd.as_str()) };
                                        let result = settings::set_local_host_port(&exe, Some(port), pwd_opt, &stop);
                                        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                            kind: HostUpdateKind::Port,
                                            result,
                                            notice: "被控端口已保存，正在重启串流服务",
                                            clear_passwords: false,
                                        });
                                    });
                                },
                                "应用端口"
                            }
                        }
                    }
                    if !host_port_err.is_empty() {
                        p { class: "p-form-error", "{host_port_err}" }
                    }
                }

                { render_rendezvous_servers_section(state) }

                section { class: "p-modal-group",
                    div { class: "p-modal-group-title", "引擎传输调优" }
                    p { class: "p-note", style: "margin-top: 0;",
                        "配置底层 Rust 串流引擎的 UPnP 自动端口映射、前向纠错 (FEC) 冗余比例与心跳超时。"
                    }
                    label { class: "p-setting-row",
                        span {
                            "UPnP 自动端口映射 (upnp)"
                            small { "尝试通过路由器 UPnP/IGD 自动开放串流端口" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            "data-act": "host-engine-upnp",
                            checked: engine_cfg.upnp,
                            onchange: move |e| {
                                state.write().host_engine_cfg.upnp = e.checked();
                            },
                        }
                    }
                    label { class: "p-form-field", "FEC 前向纠错冗余比例（1–255%，默认 20）" }
                    input {
                        class: "p-field",
                        r#type: "number",
                        min: "1",
                        max: "255",
                        placeholder: "20",
                        value: "{engine_fec_input}",
                        oninput: move |e| {
                            let mut st = state.write();
                            st.host_engine_fec_input = e.value();
                            st.host_engine_error.clear();
                        },
                    }
                    label { class: "p-form-field", "心跳超时 Ping Timeout（毫秒，-1 表示默认 20 秒）" }
                    input {
                        class: "p-field",
                        r#type: "number",
                        min: "-1",
                        placeholder: "-1",
                        value: "{engine_ping_input}",
                        oninput: move |e| {
                            let mut st = state.write();
                            st.host_engine_ping_input = e.value();
                            st.host_engine_error.clear();
                        },
                    }
                    if !engine_err.is_empty() {
                        p { class: "p-form-error", "{engine_err}" }
                    }
                    div { class: "p-inline-actions", style: "margin-top: 10px;",
                        button {
                            r#type: "button",
                            class: "p-btn p-primary",
                            "data-act": "host-save-engine-net",
                            onclick: move |_| {
                                let (fec_raw, ping_raw) = {
                                    let st = state.read();
                                    (
                                        st.host_engine_fec_input.trim().to_string(),
                                        st.host_engine_ping_input.trim().to_string(),
                                    )
                                };
                                let Ok(fec) = fec_raw.parse::<u32>() else {
                                    state.write().host_engine_error = "FEC 冗余比例须为 1 到 255 之间的整数。".to_string();
                                    return;
                                };
                                if !(1..=255).contains(&fec) {
                                    state.write().host_engine_error = "FEC 冗余比例须在 1 到 255 之间。".to_string();
                                    return;
                                }
                                let Ok(ping) = ping_raw.parse::<i32>() else {
                                    state.write().host_engine_error = "心跳超时须为 -1 或非负整数（毫秒）。".to_string();
                                    return;
                                };
                                if ping < -1 {
                                    state.write().host_engine_error = "心跳超时须大于或等于 -1（-1 表示默认 20 秒）。".to_string();
                                    return;
                                }
                                let cfg = {
                                    let mut st = state.write();
                                    st.host_engine_cfg.fec_percentage = fec;
                                    st.host_engine_cfg.ping_timeout = ping;
                                    st.host_engine_error.clear();
                                    st.host_engine_cfg.clone()
                                };
                                match settings::save_host_engine_config(&cfg) {
                                    Ok(()) => announce(state, "引擎传输调优已保存至 sunshine.conf"),
                                    Err(err) => {
                                        state.write().host_engine_error = err.clone();
                                        announce(state, format!("保存失败：{err}"));
                                    }
                                }
                            },
                            "保存传输调优"
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            disabled: busy || !host.installed,
                            onclick: move |_| {
                                spawn_refresh_host_all(state);
                                announce(state, "已刷新本机网络与 Tailscale 状态");
                            },
                            "刷新网络状态"
                        }
                    }
                }

                section { class: "p-modal-group p-bento-span-2",
                    div { class: "p-modal-group-title", "OpenSSH 远程终端与密钥管理" }
                    p { class: "p-note", style: "margin-top: 0;",
                        if host.ssh_username.trim().is_empty() {
                            "{host.ssh_status} · 端口 {host.ssh_port}"
                        } else {
                            "{host.ssh_status} · 账户 {host.ssh_username} · 端口 {host.ssh_port}"
                        }
                    }
                    p { class: "p-note", style: "margin-top: 4px;",
                        "仅信任已配对控制端的 Ed25519 公钥（authorized_keys 自动与已授权设备同步，禁用弱口令登录）。"
                    }
                    div { class: "p-inline-actions", style: "margin-top: 8px;",
                        button {
                            r#type: "button",
                            class: if host.ssh_running { "p-btn p-secondary" } else { "p-btn p-primary" },
                            disabled: busy || !host.ready,
                            onclick: move |_| {
                                let (act, msg) = if host.ssh_running {
                                    ("disableSsh", "已停止 OpenSSH 服务")
                                } else {
                                    ("enableSsh", "已启用 OpenSSH 远端终端服务")
                                };
                                spawn_host_action(state, act, msg);
                            },
                            if host.ssh_running { "停止 OpenSSH" } else { "启用 OpenSSH" }
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            disabled: busy || !host.ready,
                            onclick: move |_| {
                                state.write().set_host_tab(HostSettingsTab::Security);
                                spawn_load_authorized_devices(state);
                            },
                            "管理已授权公钥设备…"
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            disabled: busy || !host.ready,
                            onclick: move |_| { spawn_host_action(state, "openWebAccess", "已打开网页投屏窗口"); },
                            "网页免安装访问…"
                        }
                    }
                }
            },
            HostSettingsTab::FilesService => rsx! {
                section { class: "p-modal-group",
                    div { class: "p-modal-group-title", "文件收发与自定义收件目录" }
                    p { class: "p-note", style: "margin-top: 0;",
                        "伴随服务(48011)：",
                        if host.companion_listening { "监听中" } else { "待机" },
                        " · 文件传输(48012)：",
                        if host.file_transfer_listening { "监听中" } else { "待机" }
                    }
                    label { class: "p-form-field", "自定义收件目录 (file_inbox)" }
                    div { class: "p-inline-actions", style: "margin-top: 0;",
                        input {
                            class: "p-field",
                            style: "flex: 1; min-width: 180px;",
                            r#type: "text",
                            placeholder: "例如：C:\\Users\\你的用户名\\Downloads\\PiuLink",
                            value: "{file_inbox_input}",
                            oninput: move |e| {
                                let mut st = state.write();
                                st.host_file_inbox_input = e.value();
                                st.host_file_inbox_dirty = true;
                                st.host_file_inbox_error.clear();
                            },
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            "data-act": "host-save-file-inbox",
                            onclick: move |_| {
                                let raw = {
                                    let st = state.read();
                                    if st.host_file_inbox_dirty || !st.host_file_inbox_input.is_empty() {
                                        st.host_file_inbox_input.clone()
                                    } else {
                                        st.local_host.file_inbox.clone()
                                    }
                                };
                                match settings::save_local_file_inbox(&raw) {
                                    Ok(saved) => {
                                        let mut st = state.write();
                                        st.host_file_inbox_input = saved.clone();
                                        st.local_host.file_inbox = saved;
                                        st.host_file_inbox_dirty = false;
                                        st.host_file_inbox_error.clear();
                                        drop(st);
                                        announce(state, "自定义收件目录已保存");
                                    }
                                    Err(err) => {
                                        state.write().host_file_inbox_error = err.clone();
                                        announce(state, format!("保存失败：{err}"));
                                    }
                                }
                            },
                            "保存收件目录"
                        }
                    }
                    if !file_inbox_err.is_empty() {
                        p { class: "p-form-error", "{file_inbox_err}" }
                    }
                    div { class: "p-inline-actions", style: "margin-top: 10px;",
                        button {
                            r#type: "button",
                            class: "p-btn p-primary",
                            disabled: busy || !host.ready,
                            onclick: move |_| { spawn_host_action(state, "openSendFiles", "正在打开文件发送窗口"); },
                            "发送文件到设备…"
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            disabled: busy || !host.ready,
                            onclick: move |_| { spawn_host_action(state, "openInbox", "已打开收件目录"); },
                            "打开收件目录"
                        }
                    }
                }

                section { class: "p-modal-group",
                    div { class: "p-modal-group-title", "服务控制、语言与诊断" }
                    label { class: "p-setting-row",
                        span {
                            "被控端界面语言"
                            small { "支持简体中文、English 等界面语言，切换后即时同步本机托盘与服务" }
                        }
                        if !host_langs.options.is_empty() {
                            select {
                                class: "p-field",
                                value: "{host_langs.selected}",
                                onchange: move |e| { spawn_set_host_language(state, e.value()); },
                                for opt in host_langs.options.iter() {
                                    option {
                                        value: "{opt.code}",
                                        selected: opt.code == host_langs.selected,
                                        "{opt.display_name}"
                                    }
                                }
                            }
                        } else {
                            select {
                                class: "p-field",
                                disabled: true,
                                option { value: "zh-CN", selected: true, "简体中文（默认）" }
                            }
                        }
                    }
                    div { class: "p-inline-actions", style: "margin-top: 10px; flex-wrap: wrap;",
                        button {
                            r#type: "button",
                            class: "p-btn p-primary",
                            "data-act": "host-restart-engine",
                            disabled: busy || !host.installed,
                            onclick: move |_| {
                                spawn_restart_host_engine(state, "已请求重启本机串流引擎");
                            },
                            "重启串流引擎"
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            disabled: busy || !host.ready,
                            onclick: move |_| { spawn_host_action(state, "openHostLogs", "已打开被控端日志目录"); },
                            "打开被控端日志"
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            disabled: skill_export_busy,
                            onclick: move |_| { trigger_export_skill(state); },
                            if skill_export_busy { "正在导出诊断 Skill…" } else { "导出诊断 Skill" }
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-ghost",
                            onclick: move |_| open_diagnostics_upload(state, String::new()),
                            "上传诊断日志"
                        }
                    }
                }
            },
            }
        }
    }
}

fn spawn_restart_host_engine(mut state: Signal<MatteUiState>, notice: &'static str) {
    let (exe, tx, pwd) = {
        let s = state.read();
        (
            s.exe_path.clone(),
            s.tx.clone(),
            effective_host_action_password(&s),
        )
    };
    state.write().local_host_busy = true;
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let pwd_opt = (!pwd.is_empty()).then_some(pwd.as_str());
        let result = match settings::run_local_host_action(&exe, "restartEngine", pwd_opt, &stop) {
            Ok(summary) => Ok(summary),
            Err(_) => settings::run_local_host_action(&exe, "refreshStatus", None, &stop),
        };
        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
            kind: HostUpdateKind::General,
            result,
            notice,
            clear_passwords: false,
        });
    });
}

fn spawn_host_pref(
    mut state: Signal<MatteUiState>,
    name: &'static str,
    value: bool,
    notice: &'static str,
) {
    let exe = state.read().exe_path.clone();
    let tx = state.read().tx.clone();
    state.write().local_host_busy = true;
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let result = settings::set_local_host_pref(&exe, name, value, &stop);
        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
            kind: HostUpdateKind::General,
            result,
            notice,
            clear_passwords: false,
        });
    });
}

fn spawn_host_action(
    mut state: Signal<MatteUiState>,
    action: &'static str,
    notice: &'static str,
) {
    let (exe, tx, pwd) = {
        let s = state.read();
        (
            s.exe_path.clone(),
            s.tx.clone(),
            effective_host_action_password(&s),
        )
    };
    state.write().local_host_busy = true;
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let pwd_opt = (!pwd.is_empty()).then_some(pwd.as_str());
        let result = settings::run_local_host_action(&exe, action, pwd_opt, &stop);
        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
            kind: HostUpdateKind::General,
            result,
            notice,
            clear_passwords: false,
        });
    });
}

fn spawn_refresh_host_all(mut state: Signal<MatteUiState>) {
    let (exe, tx) = {
        let s = state.read();
        (s.exe_path.clone(), s.tx.clone())
    };
    {
        let mut s = state.write();
        s.local_host_busy = true;
        s.auth_devices_loading = true;
    }
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let result = settings::run_local_host_action(&exe, "refreshStatus", None, &stop);
        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
            kind: HostUpdateKind::General,
            result,
            notice: "已刷新本机被控状态",
            clear_passwords: false,
        });
        let devices = settings::list_authorized_devices(&exe, &stop);
        let _ = tx.send(UiEvent::AuthorizedDevicesLoaded {
            result: devices,
            notice: None,
        });
        let langs = settings::local_host_languages(&exe, &stop);
        let _ = tx.send(UiEvent::HostLanguagesLoaded {
            result: langs,
            notice: None,
        });
    });
}

fn spawn_load_host_languages(state: Signal<MatteUiState>) {
    let exe = state.read().exe_path.clone();
    let tx = state.read().tx.clone();
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let result = settings::local_host_languages(&exe, &stop);
        let _ = tx.send(UiEvent::HostLanguagesLoaded {
            result,
            notice: None,
        });
    });
}

fn spawn_set_host_language(state: Signal<MatteUiState>, code: String) {
    let exe = state.read().exe_path.clone();
    let tx = state.read().tx.clone();
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let result = settings::set_local_host_language(&exe, &code, &stop);
        let _ = tx.send(UiEvent::HostLanguagesLoaded {
            result,
            notice: Some("已切换被控端语言"),
        });
    });
}

fn spawn_load_authorized_devices(mut state: Signal<MatteUiState>) {
    let exe = state.read().exe_path.clone();
    let tx = state.read().tx.clone();
    state.write().auth_devices_loading = true;
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let result = settings::list_authorized_devices(&exe, &stop);
        let _ = tx.send(UiEvent::AuthorizedDevicesLoaded {
            result,
            notice: None,
        });
    });
}

fn resolve_authorized_device_change_notice(
    change: &settings::AuthorizedDeviceChange,
    success_notice: &'static str,
) -> &'static str {
    if change.declined {
        "已取消本机确认"
    } else {
        success_notice
    }
}

fn spawn_change_authorized_device(
    mut state: Signal<MatteUiState>,
    fingerprint: String,
    command: &'static str,
    password: Option<Zeroizing<String>>,
    notice: &'static str,
) {
    let exe = state.read().exe_path.clone();
    let tx = state.read().tx.clone();
    state.write().auth_devices_loading = true;
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let (result, effective_notice) = match settings::change_authorized_device(
            &exe,
            &fingerprint,
            command,
            password.as_deref().map(|s| s.as_str()),
            &stop,
        ) {
            Ok(change) => {
                let effective = resolve_authorized_device_change_notice(&change, notice);
                (Ok(change.devices), Some(effective))
            }
            Err(err) => (Err(err), None),
        };
        let _ = tx.send(UiEvent::AuthorizedDevicesLoaded {
            result,
            notice: effective_notice,
        });
    });
}

fn render_remove_confirm_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let target = s.selected_device().map(|d| d.target().to_owned()).unwrap_or_default();
    let name = s.selected_device().map(|d| d.name.clone()).unwrap_or_default();
    let busy = s.busy;
    drop(s);

    rsx! {
        div { class: "p-modal-body",
            p { "确认从本机设备列表中移除「{name}」吗？" }
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-ghost",
                onclick: move |_| { state.write().navigate_back_home(); },
                "取消"
            }
            button {
                r#type: "button",
                class: "p-btn p-danger",
                disabled: busy || target.is_empty(),
                onclick: move |_| {
                    spawn_action(state, Action::Remove(target.clone()), "正在移除设备…");
                },
                "确认移除"
            }
        }
    }
}

fn audio_exclude_paths() -> Vec<std::path::PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        paths.push(
            std::path::PathBuf::from(dir)
                .join("PiuLink")
                .join("Host")
                .join("audio-exclude-processes.txt"),
        );
    }
    if let Some(dir) = std::env::var_os("PROGRAMDATA") {
        paths.push(
            std::path::PathBuf::from(dir)
                .join("PiuLink")
                .join("Host")
                .join("audio-exclude-processes.txt"),
        );
    }
    paths
}

fn load_audio_exclude_processes() -> String {
    for path in audio_exclude_paths() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            let cleaned = text.trim();
            if !cleaned.is_empty() {
                return cleaned.to_string();
            }
        }
    }
    String::new()
}

fn save_audio_exclude_processes(value: &str) -> Result<(), String> {
    let trimmed = value.trim();
    let paths = audio_exclude_paths();
    let mut saved_any = false;
    let mut last_err = None;
    for path in paths {
        if let Some(parent) = path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                last_err = Some(e.to_string());
                continue;
            }
        }
        match std::fs::write(&path, trimmed) {
            Ok(()) => saved_any = true,
            Err(e) => last_err = Some(e.to_string()),
        }
    }
    if saved_any {
        Ok(())
    } else {
        Err(last_err.unwrap_or_else(|| "无法写入声音屏蔽配置".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_device(id: &str, name: &str, addr: &str) -> Device {
        Device {
            id: Some(id.to_string()),
            name: name.to_string(),
            address: addr.to_string(),
            display_id: Some("display_1".to_string()),
            stream_settings: Some(StreamSettings::default()),
            created_at: Some("2026-12-01T00:00:00Z".to_string()),
            last_connected_at: Some("2026-12-12T10:00:00Z".to_string()),
            recent_applications: Some(vec!["Desktop".to_string(), "Steam".to_string()]),
            recent_apps: Some(vec![Application {
                name: "Desktop".to_string(),
                id: Some(1),
            }]),
            favorite_apps: Some(std::collections::BTreeMap::from([(
                "host-1".to_string(),
                BTreeSet::from([1u32]),
            )])),
            has_unlock_credential: true,
        }
    }

    fn populated_state() -> (MatteUiState, tokio_mpsc::UnboundedReceiver<UiEvent>) {
        let (tx, rx) = tokio_mpsc::unbounded_channel();
        let mut s = MatteUiState::new(PathBuf::from("PiuLink.Client.Rust.exe"), tx, false);
        let id1 = Uuid::new_v4().to_string();
        let id2 = Uuid::new_v4().to_string();
        s.devices = vec![
            sample_device(&id1, "工作站 A", "192.168.1.10"),
            sample_device(&id2, "客厅主机", "192.168.1.20"),
        ];
        s.selected_id = id1;
        s.app_host_id = Some("host-1".to_string());
        s.apps = vec![
            Application { name: "Desktop".to_string(), id: Some(1) },
            Application { name: "Steam Big Picture".to_string(), id: Some(2) },
            Application { name: "Windows Terminal".to_string(), id: Some(3) },
            Application { name: "Blender".to_string(), id: Some(4) },
        ];
        s.displays = vec![
            Display {
                name: "主显示器 4K".to_string(),
                device_id: "display_1".to_string(),
                is_primary: true,
                is_virtual: false,
                width: Some(3840),
                height: Some(2160),
                scale_percent: Some(150),
                scale_options: vec![100, 125, 150, 200],
                supports_window_gathering: Some(true),
                supports_display_scaling: Some(true),
                ..Display::default()
            },
            Display {
                name: "PiuLink 超级隐私屏".to_string(),
                device_id: "vdd_0".to_string(),
                is_primary: false,
                is_virtual: true,
                supports_exclusive_capture: Some(true),
                width: Some(2560),
                height: Some(1440),
                scale_options: vec![100, 125, 150],
                supports_window_gathering: Some(true),
                supports_display_scaling: Some(true),
                ..Display::default()
            },
        ];
        s.local_host = LocalHostSummary {
            installed: true,
            ready: true,
            enabled: true,
            link: Some(Zeroizing::new("https://atipiu.org:8443/piulink/join#test-token".into())),
            approval_id: Some(Uuid::new_v4()),
            approval_label: Some("iPad Pro".to_string()),
            has_password: true,
            public_enabled: true,
            host_port: 47989,
            addresses: vec!["192.168.1.50".to_string()],
            host_fingerprint: Some("ABCD1234".to_string()),
            authorized_device_count: Some(2),
            auto_start: true,
            silent_start: true,
            recover_windows: true,
            session_guardian: true,
            vdd_installed: true,
            vdd_enabled: true,
            vdd_status: "已启用".to_string(),
            mic_ready: false,
            mic_has_package: true,
            mic_status: "待安装".to_string(),
            tailscale_ready: true,
            tailscale_ip: Some("100.64.0.9".to_string()),
            ssh_running: true,
            ssh_status: "运行中".to_string(),
            ssh_username: "atipiu".to_string(),
            ssh_port: 22,
            active_stream_count: 1,
            companion_listening: true,
            file_transfer_listening: true,
            file_inbox: r"C:\Users\Public\Downloads".to_string(),
            rendezvous_servers: piulink_host_core::access_authority::default_rendezvous_servers(),
        };
        s.auth_devices = vec![
            AuthorizedDeviceSummary {
                fingerprint: "AB".repeat(32),
                name: "MacBook Air".to_string(),
                trusted: true,
                last_connected: "2026-12-12T10:00:00Z".to_string(),
            },
            AuthorizedDeviceSummary {
                fingerprint: "CD".repeat(32),
                name: "Android Tablet".to_string(),
                trusted: false,
                last_connected: String::new(),
            },
        ];
        s.host_languages = settings::HostLanguagesState {
            selected: "zh-CN".to_string(),
            options: piulink_matte_ui::i18n::supported_languages()
                .iter()
                .map(|lang| settings::HostLanguageOption {
                    code: lang.code.clone(),
                    display_name: lang.name.clone(),
                })
                .collect(),
        };
        s.transfers = vec![
            TransferItem {
                id: 1,
                name: "demo.zip".to_string(),
                detail: "正在发送 1/1".to_string(),
                progress: 45.0,
                status: TransferStatus::Sending,
            },
            TransferItem {
                id: 2,
                name: "notes.txt".to_string(),
                detail: "远端已确认保存".to_string(),
                progress: 100.0,
                status: TransferStatus::Done,
            },
            TransferItem {
                id: 3,
                name: "broken.bin".to_string(),
                detail: "连接中断".to_string(),
                progress: 0.0,
                status: TransferStatus::Failed,
            },
        ];
        (s, rx)
    }

    #[derive(Clone)]
    struct HarnessProps {
        init: Arc<Mutex<Option<MatteUiState>>>,
        render_menu: bool,
        render_modal: bool,
    }

    impl PartialEq for HarnessProps {
        fn eq(&self, _other: &Self) -> bool {
            false
        }
    }

    fn render_harness(state: MatteUiState, render_menu: bool, render_modal: bool) {
        #[component]
        fn Harness(props: HarnessProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("harness state initialized once")
            });
            let in_settings_cockpit = state.read().modal == ModalKind::Settings;
            rsx! {
                div {
                    if in_settings_cockpit {
                        InWindowSettingsCockpit { state }
                    } else {
                        HomeContent { state }
                    }
                    HomeFooterBar { state }
                    if props.render_menu {
                        ContextMenu { state }
                    }
                    if props.render_modal && !in_settings_cockpit {
                        ModalOverlay { state }
                    }
                }
            }
        }

        let props = HarnessProps {
            init: Arc::new(Mutex::new(Some(state))),
            render_menu,
            render_modal,
        };
        let mut dom = VirtualDom::new_with_props(Harness, props);
        dom.rebuild_in_place();
    }

    #[test]
    fn every_home_state_modal_tab_and_scope_renders_without_panic() {
        // 1. Empty Home + Footer
        let (tx, _rx) = tokio_mpsc::unbounded_channel();
        let empty = MatteUiState::new(PathBuf::from("PiuLink.Client.Rust.exe"), tx, false);
        render_harness(empty, false, false);

        // 2. Populated Home + ContextMenu + connecting & error states
        let (mut s, _rx) = populated_state();
        s.connecting = true;
        s.busy = true;
        s.progress = 0.6;
        s.connection_text = "正在握手…".to_string();
        s.error = "连接超时".to_string();
        s.menu_open = true;
        render_harness(s, true, false);

        // 3. Every ModalKind variant
        let pid = Uuid::new_v4();
        let all_modals: Vec<ModalKind> = vec![
            ModalKind::None,
            ModalKind::NewConnection,
            ModalKind::Discovered,
            ModalKind::HistoryRoutes {
                profile_filter: Some(pid),
                retry_reason: Some("原配对证书已失效".to_string()),
            },
            ModalKind::DeviceRoutes,
            ModalKind::EditDevice,
            ModalKind::UnlockCredential,
            ModalKind::Apps,
            ModalKind::Displays,
            ModalKind::Ssh,
            ModalKind::Transfer,
            ModalKind::About,
            ModalKind::RemoveDeviceConfirm,
            ModalKind::HostInviteQr,
        ];
        for modal in all_modals {
            let (mut s, _rx) = populated_state();
            s.modal = modal;
            render_harness(s, false, true);
        }

        // 4. NewConnection Manual tab with Advanced open
        let (mut s, _rx) = populated_state();
        s.modal = ModalKind::NewConnection;
        s.new_conn_tab = NewConnTab::Manual;
        s.new_advanced_open = true;
        render_harness(s, false, true);

        // 5. AuthPrompt across all 4 prompt kinds
        for kind in ["authorize", "compare", "streamReplace", "reconfigure"] {
            let (mut s, _rx) = populated_state();
            let (reply_tx, _reply_rx) = std_mpsc::channel();
            s.pending_prompt = Some(PendingPrompt {
                prompt: Prompt {
                    id: 1,
                    kind: kind.to_string(),
                    host: "工作站 A".to_string(),
                    fingerprint: "ABCDEF0123456789ABCDEF0123456789".to_string(),
                    status: "PasswordRejected".to_string(),
                    sequence: None,
                    text: None,
                },
                reply: Some(reply_tx),
                password_input: Zeroizing::new("secret".to_string()),
            });
            s.modal = ModalKind::AuthPrompt;
            render_harness(s, false, true);
        }

        // 6. Apps modal across All / Recent / Favorites + search filter
        for filter in [AppFilter::All, AppFilter::Recent, AppFilter::Favorites] {
            let (mut s, _rx) = populated_state();
            s.modal = ModalKind::Apps;
            s.app_filter = filter;
            s.app_search = "desk".to_string();
            render_harness(s, false, true);
        }

        // 7. Settings -> Client across ALL 5 SettingsTab variants
        for tab in [
            SettingsTab::Stream,
            SettingsTab::Appearance,
            SettingsTab::Diagnostics,
            SettingsTab::Updates,
            SettingsTab::Community,
        ] {
            let (mut s, _rx) = populated_state();
            s.modal = ModalKind::Settings;
            s.settings_scope = SettingsScope::Client;
            s.settings_tab = tab;
            s.custom_port_enabled = true;
            s.diag_confirm_open = true;
            s.diag_preview = "{\"scope\":\"app-only\"}".to_string();
            s.update_status = "当前已是最新版本。".to_string();
            render_harness(s, false, true);
        }

        // 8. Settings -> Host across ALL 5 HostSettingsTab variants
        for host_tab in [
            HostSettingsTab::Security,
            HostSettingsTab::VideoEncoder,
            HostSettingsTab::DisplayRuntime,
            HostSettingsTab::Network,
            HostSettingsTab::FilesService,
        ] {
            let (mut s, _rx) = populated_state();
            s.modal = ModalKind::Settings;
            s.settings_scope = SettingsScope::Host;
            s.host_tab = host_tab;
            s.host_port_custom_enabled = true;
            s.local_host_error = "示例错误".to_string();
            render_harness(s, false, true);
        }
    }

    #[test]
    fn helpers_and_state_reducers_preserve_security_and_behavior_invariants() {
        // Device naming & endpoint combination
        assert_eq!(derive_device_name("  客厅  ", "192.168.1.5"), "客厅");
        assert_eq!(
            derive_device_name("", "https://atipiu.org:8443/piulink/join#abc"),
            "受邀电脑"
        );
        assert_eq!(derive_device_name("", "192.168.1.5:47989"), "192.168.1.5");

        assert_eq!(combine_host_and_port("192.168.1.5", "48000"), "192.168.1.5:48000");
        assert_eq!(combine_host_and_port("192.168.1.5:47989", "48000"), "192.168.1.5:47989");
        assert_eq!(combine_host_and_port("::1", "48000"), "[::1]:48000");
        assert_eq!(combine_host_and_port("[::1]", "48000"), "[::1]:48000");
        assert_eq!(combine_host_and_port("[::1]:47989", "48000"), "[::1]:47989");
        assert_eq!(
            combine_host_and_port("https://example.com/join#x", "48000"),
            "https://example.com/join#x"
        );

        // Video codecs mask
        assert_eq!(available_video_codecs(None), vec!["auto", "H.264", "HEVC", "AV1"]);
        assert_eq!(available_video_codecs(Some(0)), vec!["auto", "H.264"]);
        assert_eq!(available_video_codecs(Some(0x0100)), vec!["auto", "H.264", "HEVC"]);
        assert_eq!(available_video_codecs(Some(0x010000)), vec!["auto", "H.264", "AV1"]);

        // App classification & monogram
        assert!(classify_app("Desktop") == AppCategory::Desktop);
        assert!(classify_app("远程桌面") == AppCategory::Desktop);
        assert!(classify_app("Steam") == AppCategory::Game);
        assert!(classify_app("VS Code Studio") == AppCategory::Tool);
        assert!(classify_app("Blender") == AppCategory::Other);
        assert_eq!(app_monogram("blender"), "B");
        assert_eq!(app_monogram("  "), "A");

        // Prompt status text coverage
        for status in [
            "PasswordRejected",
            "ApprovalTimedOut",
            "ApprovalInterrupted",
            "Declined",
            "Unknown",
        ] {
            assert!(!prompt_status_text(status).is_empty());
        }

        // QR SVG generation
        let svg = qr_svg_markup_sized("https://atipiu.org:8443/piulink/join#test", 180)
            .expect("qr svg");
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("width=\"180\""));
        assert!(svg.contains("<rect"));

        // MatteUiState reducers: clear_host_passwords zeroes ALL password fields
        let (mut s, _rx) = populated_state();
        s.host_new_pwd_input = "NewSecret123".to_string();
        s.host_action_pwd_input = "ActionSecret123".to_string();
        s.edit_unlock_input = "Pin9988".to_string();
        clear_host_passwords(&mut s);
        assert!(s.host_new_pwd_input.is_empty());
        assert!(s.host_action_pwd_input.is_empty());
        assert!(s.edit_unlock_input.is_empty());

        // SSH device switching & disconnect
        assert!(s.open_ssh_device("dev-1"));
        assert_eq!(s.modal, ModalKind::Ssh);
        assert!(!s.open_ssh_device("dev-1"));
        s.ssh_connected = true;
        s.disconnect_ssh();
        assert!(!s.ssh_connected);
        assert!(!s.ssh_connecting);

        // Receiver lifecycle
        let req1 = s.begin_receiver("工作站 A");
        assert!(s.is_current_receiver(&req1));
        let req2 = s.begin_receiver("客厅主机");
        assert!(req1.load(Ordering::Acquire));
        assert!(!s.is_current_receiver(&req1));
        assert!(s.is_current_receiver(&req2));
        s.stop_receiver();
        assert!(req2.load(Ordering::Acquire));

        // Cancel active work
        let cancel = Arc::new(AtomicBool::new(false));
        s.active_cancel = Some(cancel.clone());
        s.busy = true;
        s.connecting = true;
        s.progress = 0.5;
        s.cancel_active_work();
        assert!(cancel.load(Ordering::Acquire));
        assert!(!s.busy);
        assert!(!s.connecting);
        assert_eq!(s.progress, 0.0);
    }

    #[derive(Default)]
    struct MutationAttrCollector {
        classes: Vec<String>,
        templates: Vec<String>,
        texts: Vec<String>,
        data_acts: Vec<String>,
        event_listeners: Vec<(&'static str, dioxus::dioxus_core::ElementId)>,
        act_element_ids: std::collections::HashMap<String, dioxus::dioxus_core::ElementId>,
        last_template_acts: std::collections::HashMap<Vec<u8>, String>,
    }

    impl dioxus::dioxus_core::WriteMutations for MutationAttrCollector {
        fn append_children(&mut self, _id: dioxus::dioxus_core::ElementId, _m: usize) {}
        fn assign_node_id(&mut self, path: &'static [u8], id: dioxus::dioxus_core::ElementId) {
            if let Some(act) = self.last_template_acts.get(path) {
                self.act_element_ids.insert(act.clone(), id);
            }
        }
        fn create_placeholder(&mut self, _id: dioxus::dioxus_core::ElementId) {}
        fn create_text_node(&mut self, value: &str, _id: dioxus::dioxus_core::ElementId) {
            self.texts.push(value.to_string());
        }
        fn load_template(&mut self, template: dioxus::dioxus_core::Template, index: usize, id: dioxus::dioxus_core::ElementId) {
            self.last_template_acts.clear();
            if let Some(root) = template.roots.get(index) {
                let mut path = Vec::new();
                self.collect_template_node(root, &mut path);
                if let Some(act) = self.last_template_acts.get(&path) {
                    self.act_element_ids.insert(act.clone(), id);
                }
            }
        }
        fn replace_node_with(&mut self, _id: dioxus::dioxus_core::ElementId, _m: usize) {}
        fn replace_placeholder_with_nodes(&mut self, _path: &'static [u8], _m: usize) {}
        fn insert_nodes_after(&mut self, _id: dioxus::dioxus_core::ElementId, _m: usize) {}
        fn insert_nodes_before(&mut self, _id: dioxus::dioxus_core::ElementId, _m: usize) {}
        fn set_attribute(
            &mut self,
            name: &'static str,
            _ns: Option<&'static str>,
            value: &dioxus::dioxus_core::AttributeValue,
            id: dioxus::dioxus_core::ElementId,
        ) {
            if let dioxus::dioxus_core::AttributeValue::Text(text) = value {
                if name == "class" {
                    self.classes.push(text.clone());
                } else if name == "data-act" {
                    self.data_acts.push(text.clone());
                    self.act_element_ids.insert(text.clone(), id);
                }
            }
        }
        fn set_node_text(&mut self, value: &str, _id: dioxus::dioxus_core::ElementId) {
            self.texts.push(value.to_string());
        }
        fn create_event_listener(&mut self, name: &'static str, id: dioxus::dioxus_core::ElementId) {
            self.event_listeners.push((name, id));
        }
        fn remove_event_listener(&mut self, _name: &'static str, _id: dioxus::dioxus_core::ElementId) {}
        fn remove_node(&mut self, _id: dioxus::dioxus_core::ElementId) {}
        fn push_root(&mut self, _id: dioxus::dioxus_core::ElementId) {}
    }

    impl MutationAttrCollector {
        fn collect_template_node(&mut self, node: &dioxus::dioxus_core::TemplateNode, path: &mut Vec<u8>) {
            match node {
                dioxus::dioxus_core::TemplateNode::Element { attrs, children, .. } => {
                    for attr in *attrs {
                        if let dioxus::dioxus_core::TemplateAttribute::Static { name, value, .. } = attr {
                            if *name == "class" {
                                self.templates.push((*value).to_string());
                            } else if *name == "data-act" {
                                self.data_acts.push((*value).to_string());
                                self.last_template_acts.insert(path.clone(), (*value).to_string());
                            }
                        }
                    }
                    for (idx, child) in children.iter().enumerate() {
                        path.push(idx as u8);
                        self.collect_template_node(child, path);
                        path.pop();
                    }
                }
                dioxus::dioxus_core::TemplateNode::Text { text } => {
                    self.texts.push((*text).to_string());
                }
                _ => {}
            }
        }

        fn has_class(&self, needle: &str) -> bool {
            self.classes
                .iter()
                .chain(self.templates.iter())
                .any(|cls| cls.split_whitespace().any(|tok| tok == needle))
        }

        fn has_text(&self, needle: &str) -> bool {
            self.texts.iter().any(|t| t.contains(needle))
        }

        fn has_data_act(&self, needle: &str) -> bool {
            self.data_acts.iter().any(|a| a == needle)
        }
    }

    fn render_and_collect_classes(
        state: MatteUiState,
        render_menu: bool,
        render_modal: bool,
    ) -> MutationAttrCollector {
        #[component]
        fn MotionHarness(props: HarnessProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("motion harness state initialized once")
            });
            let s = state.read();
            let root_classes = s.root_classes();
            let home_class = s.home_page_class();
            let in_settings_cockpit = s.modal == ModalKind::Settings;
            let toast_visible = s.toast_visible;
            let toast_serial = s.toast_serial;
            drop(s);
            rsx! {
                div {
                    id: "piulink-demo",
                    class: "{root_classes}",
                    main {
                        id: "p-home",
                        class: "{home_class}",
                        if in_settings_cockpit {
                            InWindowSettingsCockpit { state }
                        } else {
                            HomeContent { state }
                        }
                        HomeFooterBar { state }
                    }
                    if props.render_menu {
                        ContextMenu { state }
                    }
                    if props.render_modal && !in_settings_cockpit {
                        ModalOverlay { state }
                    }
                    div {
                        key: "toast-{toast_serial}",
                        id: "p-toast",
                        class: if toast_visible { "is-visible pl-toast" } else { "" },
                    }
                }
            }
        }

        let props = HarnessProps {
            init: Arc::new(Mutex::new(Some(state))),
            render_menu,
            render_modal,
        };
        let mut dom = VirtualDom::new_with_props(MotionHarness, props);
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);
        collector
    }

    #[test]
    fn canonical_motion_tokens_keyframes_and_virtualdom_classes_match_1_to_1() {
        // 1. Full stylesheet contains every canonical motion token, keyframe & utility class
        let css = &*FULL_MATTE_CSS;
        for token in crate::matte_theme::MOTION_TOKEN_NAMES {
            assert!(css.contains(token), "missing motion token in Windows CSS: {token}");
        }
        for kf in crate::matte_theme::KEYFRAME_NAMES {
            assert!(
                css.contains(&format!("@keyframes {kf}")),
                "missing motion keyframe in Windows CSS: {kf}"
            );
        }
        for cls in crate::matte_theme::MOTION_CLASS_NAMES {
            assert!(
                css.contains(&format!(".{cls}")),
                "missing motion class in Windows CSS: .{cls}"
            );
        }

        // 2. Forward page transition: Home -> Settings (Client tabs, rendered in-window — NEVER popup modal)
        let (mut s, _rx) = populated_state();
        s.navigate_to_modal(ModalKind::Settings);
        s.set_settings_scope(SettingsScope::Client);
        assert_eq!(s.nav_dir, NavDirection::Forward);
        assert_eq!(s.active_modal_motion_class(), "pl-page-forward");
        s.set_settings_tab(SettingsTab::Appearance);
        let dom = render_and_collect_classes(s, false, true);
        assert!(!dom.has_class("pl-modal-backdrop"), "Settings must NOT render as an overlay popup modal");
        assert!(dom.has_class("pl-page-forward"), "missing pl-page-forward on Settings");
        assert!(dom.has_class("pl-tab-panel"), "missing pl-tab-panel on Settings tab");

        // 3. Settings Host scope & live status dot pulse
        let (mut s, _rx) = populated_state();
        s.navigate_to_modal(ModalKind::Settings);
        s.set_settings_scope(SettingsScope::Host);
        s.set_host_tab(HostSettingsTab::Network);
        let dom = render_and_collect_classes(s, false, true);
        assert!(dom.has_class("pl-tab-panel"), "missing pl-tab-panel on Host tab");
        assert!(dom.has_class("pl-status-dot-live"), "missing pl-status-dot-live on ready host");

        // 4. Back navigation: Settings -> Home applies pl-page-back on #p-home
        let (mut s, _rx) = populated_state();
        s.navigate_to_modal(ModalKind::Apps);
        assert_eq!(s.active_modal_motion_class(), "pl-page-forward");
        s.navigate_back_home();
        assert_eq!(s.nav_dir, NavDirection::Back);
        assert_eq!(s.home_page_class(), "pl-page-back");
        let dom = render_and_collect_classes(s, false, false);
        assert!(dom.has_class("pl-page-back"), "missing pl-page-back when returning Home");

        // 5. Dialog modal spring class (NewConnection / About / HostInviteQr / Edit / Unlock / Remove / AuthPrompt)
        for dialog in [
            ModalKind::NewConnection,
            ModalKind::About,
            ModalKind::HostInviteQr,
            ModalKind::EditDevice,
            ModalKind::UnlockCredential,
            ModalKind::RemoveDeviceConfirm,
        ] {
            let (mut s, _rx) = populated_state();
            s.navigate_to_modal(dialog);
            assert_eq!(s.active_modal_motion_class(), "pl-modal-card");
            let dom = render_and_collect_classes(s, false, true);
            assert!(dom.has_class("pl-modal-backdrop"));
            assert!(dom.has_class("pl-modal-card"));
        }

        // 6. Popover (ContextMenu) + Toast + Reduced Motion root override
        let (mut s, _rx) = populated_state();
        s.menu_open = true;
        s.toast = "已复制".to_string();
        s.toast_visible = true;
        s.reduced_motion = true;
        assert!(s.root_classes().contains("pl-reduced-motion"));
        assert!(s.root_classes().contains("p-reduced-motion"));
        let dom = render_and_collect_classes(s, true, false);
        assert!(dom.has_class("pl-popover"), "missing pl-popover on ContextMenu");
        assert!(dom.has_class("pl-toast"), "missing pl-toast on visible toast");
        assert!(dom.has_class("pl-reduced-motion"), "missing pl-reduced-motion on root");
    }

    #[test]
    fn concurrent_multi_host_streams_coexist_and_close_independently() {
        let (mut s, _rx) = populated_state();
        let host_a = s.devices[0].target().to_owned();
        let host_b = s.devices[1].target().to_owned();

        let ctrl_a = Arc::new(ReconfigureControl::default());
        let run_a = Arc::new(AtomicBool::new(true));
        let cancel_a = Arc::new(AtomicBool::new(false));
        ctrl_a.set_ready(true);
        s.live_streams.push(ConcurrentStream {
            serial: 1,
            dest: ActiveStreamTarget {
                target: host_a.clone(),
                app: Application { id: Some(1), name: "Desktop".to_string() },
                privacy: false,
                route_id: None,
            },
            running: run_a.clone(),
            cancel: cancel_a,
            reconfigure: ctrl_a.clone(),
        });

        let ctrl_b = Arc::new(ReconfigureControl::default());
        let run_b = Arc::new(AtomicBool::new(true));
        let cancel_b = Arc::new(AtomicBool::new(false));
        ctrl_b.set_ready(true);
        s.live_streams.push(ConcurrentStream {
            serial: 2,
            dest: ActiveStreamTarget {
                target: host_b.clone(),
                app: Application { id: Some(1), name: "Desktop".to_string() },
                privacy: false,
                route_id: None,
            },
            running: run_b.clone(),
            cancel: cancel_b,
            reconfigure: ctrl_b.clone(),
        });

        assert!(s.is_target_streaming(&host_a));
        assert!(s.is_target_streaming(&host_b));
        s.selected_id = host_a.clone();
        assert!(s.can_reconfigure_active_stream());
        s.selected_id = host_b.clone();
        assert!(s.can_reconfigure_active_stream());

        // Closing host A leaves host B streaming undisturbed.
        run_a.store(false, Ordering::Release);
        s.live_streams.retain(|e| e.serial != 1);
        assert!(!s.is_target_streaming(&host_a));
        assert!(s.is_target_streaming(&host_b));
        assert!(s.can_reconfigure_active_stream());
    }

    #[test]
    fn active_stream_reconfigure_flow_saves_stops_and_restarts_once() {
        let (mut s, _rx) = populated_state();
        let active_id = s.selected_id.clone();
        let other_id = s.devices[1].target().to_owned();
        let control = Arc::new(ReconfigureControl::default());
        let cancel = Arc::new(AtomicBool::new(false));
        let dest = ActiveStreamTarget {
            target: active_id.clone(),
            app: Application {
                id: Some(1),
                name: "Desktop".to_string(),
            },
            privacy: false,
            route_id: None,
        };
        s.active_cancel = Some(cancel.clone());
        s.active_reconfigure = Some(control.clone());
        s.active_stream_dest = Some(dest.clone());
        s.busy = true;
        s.connecting = true;

        // Before first frame, reconfigure is not yet ready.
        assert!(s.is_streaming_selected_device());
        assert!(!s.can_reconfigure_active_stream());
        assert!(s.begin_reconfigure_save().is_none());

        // Publish rich displays and mark stream ready.
        control.publish_displays(vec![Display {
            device_id: "vdd_live".to_string(),
            name: "Live Virtual".to_string(),
            is_virtual: true,
            supports_window_gathering: Some(true),
            supports_display_scaling: Some(true),
            ..Display::default()
        }]);
        control.set_ready(true);
        assert!(s.can_reconfigure_active_stream());
        assert!(s.sync_active_stream_displays());
        assert_eq!(s.displays_for_selected()[0].device_id, "vdd_live");

        // Switching to another device prevents reconfiguring the streaming host.
        s.selected_id = other_id.clone();
        assert!(!s.is_streaming_selected_device());
        assert!(!s.can_reconfigure_active_stream());
        s.selected_id = active_id.clone();
        assert!(s.can_reconfigure_active_stream());

        // Trigger reconfigure save with updated settings.
        s.draft_settings.resolution = "2560x1440".to_string();
        s.draft_settings.frames_per_second = 120;
        s.draft_display = Some("vdd_live".to_string());
        let (target, settings, display, _save_cancel) =
            s.begin_reconfigure_save().expect("should begin reconfigure save");
        assert_eq!(target, active_id);
        assert_eq!(settings.resolution, "2560x1440");
        assert_eq!(settings.frames_per_second, 120);
        assert_eq!(display.as_deref(), Some("vdd_live"));
        assert!(!s.can_reconfigure_active_stream());

        // Complete Configure reply -> requests stream stop and transitions to Stopping.
        let mut updated = s.devices[0].clone();
        updated.stream_settings = Some(settings.clone());
        updated.display_id = display.clone();
        let notice = s.finish_reconfigure_save(Ok(Reply::Configured(updated)));
        assert!(notice.contains("正在关闭当前串流"), "unexpected notice: {notice}");
        assert!(control.is_requested());

        // Stream finishes with StreamReadyToReconfigure -> consumes restart once with peer app_id.
        let peer = RecoveryPeer::for_window_test();
        let (restart_dest, restart_settings, restart_display) = s
            .take_pending_reconfigure_restart(Some(dest.clone()), &peer, false)
            .expect("should restart stream with updated settings");
        assert_eq!(restart_dest.target, active_id);
        assert_eq!(restart_dest.app.id, Some(7));
        assert_eq!(restart_settings.resolution, "2560x1440");
        assert_eq!(restart_settings.frames_per_second, 120);
        assert_eq!(restart_display.as_deref(), Some("vdd_live"));
        assert!(s
            .take_pending_reconfigure_restart(Some(dest.clone()), &peer, false)
            .is_none());

        // Cancellation or device switch must prevent restart.
        s.pending_reconfigure = Some(PendingReconfigure::Stopping {
            target: active_id.clone(),
            settings: settings.clone(),
            display: display.clone(),
            privacy: false,
        });
        assert!(s
            .take_pending_reconfigure_restart(Some(dest.clone()), &peer, true)
            .is_none());
        s.pending_reconfigure = Some(PendingReconfigure::Stopping {
            target: active_id,
            settings,
            display,
            privacy: false,
        });
        s.selected_id = other_id;
        assert!(s
            .take_pending_reconfigure_restart(Some(dest), &peer, false)
            .is_none());

        // VirtualDom renders Settings modal cleanly while active stream is ready to reconfigure.
        let (mut render_state, _rx2) = populated_state();
        let ready_ctrl = Arc::new(ReconfigureControl::default());
        ready_ctrl.set_ready(true);
        render_state.active_reconfigure = Some(ready_ctrl);
        render_state.active_stream_dest = Some(ActiveStreamTarget {
            target: render_state.selected_id.clone(),
            app: Application {
                id: Some(1),
                name: "Desktop".to_string(),
            },
            privacy: false,
            route_id: None,
        });
        render_state.busy = true;
        render_state.connecting = true;
        render_state.navigate_to_modal(ModalKind::Settings);
        let dom = render_and_collect_classes(render_state, false, true);
        assert!(dom.has_class("p-banner"));
    }

    #[test]
    fn display_capabilities_filter_modes_scales_and_preserve_custom_values() {
        use crate::commands::DisplayMode;

        let physical = Display {
            device_id: "phys-1".to_string(),
            name: "Dell 4K".to_string(),
            is_primary: true,
            is_virtual: false,
            width: Some(3840),
            height: Some(2160),
            modes: vec![
                DisplayMode { width: 1920, height: 1080, fps: 60 },
                DisplayMode { width: 3840, height: 2160, fps: 60 },
                DisplayMode { width: 3840, height: 2160, fps: 120 },
            ],
            scale_percent: Some(150),
            scale_options: vec![100, 150, 200],
            supports_window_gathering: Some(true),
            supports_display_scaling: Some(true),
            ..Display::default()
        };
        let virtual_disp = Display {
            device_id: "vdd-0".to_string(),
            name: "PiuLink Virtual".to_string(),
            is_primary: false,
            is_virtual: true,
            supports_exclusive_capture: Some(true),
            width: Some(2560),
            height: Some(1440),
            modes: vec![
                DisplayMode { width: 1920, height: 1080, fps: 60 },
                DisplayMode { width: 2560, height: 1440, fps: 90 },
                DisplayMode { width: 2560, height: 1440, fps: 144 },
            ],
            scale_options: vec![100, 125, 175],
            supports_window_gathering: Some(true),
            supports_display_scaling: Some(true),
            ..Display::default()
        };
        let displays = vec![physical.clone(), virtual_disp.clone()];

        // 1. Physical display with supported resolution + custom preferred FPS (75) preserved!
        let caps = resolve_display_capabilities(&displays, None, false, "3840x2160", 75, 150);
        assert_eq!(caps.active_display.as_ref().unwrap().device_id, "phys-1");
        assert_eq!(caps.resolutions, vec!["1920x1080", "3840x2160"]);
        assert_eq!(caps.fps_options, vec![60, 75, 120]);
        assert_eq!(caps.scale_options, vec![0, 100, 150, 200]);
        assert!(caps.supports_display_scaling);
        assert!(caps.supports_window_gathering);

        // 2. Virtual display selected -> respects virtual modes & scale options, disables gather_windows.
        let v_caps = resolve_display_capabilities(
            &displays,
            Some("vdd-0"),
            false,
            "2560x1440",
            144,
            135,
        );
        assert_eq!(v_caps.active_display.as_ref().unwrap().device_id, "vdd-0");
        assert_eq!(v_caps.resolutions, vec!["1920x1080", "2560x1440"]);
        assert_eq!(v_caps.fps_options, vec![90, 144]);
        assert_eq!(v_caps.scale_options, vec![0, 100, 125, 135, 175]);
        assert!(v_caps.supports_display_scaling);
        assert!(!v_caps.supports_window_gathering);
        assert!(v_caps.window_gathering_note.is_some());

        // 3. Privacy mode selects exclusive virtual display and preserves custom saved resolution + FPS.
        let p_caps = resolve_display_capabilities(&displays, None, true, "2048x1152", 165, 0);
        assert_eq!(p_caps.active_display.as_ref().unwrap().device_id, "vdd-0");
        assert!(p_caps.resolutions.contains(&"2048x1152".to_string()));
        assert!(p_caps.fps_options.contains(&165));
        assert!(!p_caps.supports_window_gathering);

        // 4. Legacy host reporting supports_display_scaling=false & supports_window_gathering=false.
        let legacy_host_display = Display {
            supports_window_gathering: Some(false),
            supports_display_scaling: Some(false),
            ..physical
        };
        let l_caps = resolve_display_capabilities(
            &[legacy_host_display],
            None,
            false,
            "1920x1080",
            60,
            125,
        );
        assert!(!l_caps.supports_display_scaling);
        assert!(l_caps.display_scaling_note.is_some());
        assert!(!l_caps.supports_window_gathering);
        assert!(l_caps.window_gathering_note.is_some());
        assert!(l_caps.scale_options.contains(&125));
    }

    #[test]
    fn host_advertised_scale_options_are_filtered_to_supported_scales() {
        let display = Display {
            device_id: "phys-1".to_string(),
            name: "Monitor".to_string(),
            is_primary: true,
            is_virtual: false,
            width: Some(3840),
            height: Some(2160),
            modes: vec![],
            scale_percent: Some(150),
            // 110, 140, 425 are outside StreamExtras::SCALES
            scale_options: vec![100, 110, 125, 140, 150, 350, 400, 425],
            supports_window_gathering: Some(true),
            supports_display_scaling: Some(true),
            supports_exclusive_capture: None,
        };
        let caps = resolve_display_capabilities(&[display], None, false, "1920x1080", 60, 0);
        assert_eq!(caps.scale_options, vec![0, 100, 125, 150, 350, 400]);
        for &opt in &caps.scale_options {
            assert!(crate::profile_settings::StreamExtras::SCALES.contains(&opt));
        }
    }

    #[test]
    fn display_modal_inherits_global_default_settings_when_device_has_none() {
        let mut custom_global = StreamSettings::default();
        custom_global.resolution = "2560x1440".to_string();
        custom_global.frames_per_second = 120;
        let device_without_settings: Device = serde_json::from_str(
            r#"{"id":"f2f1ef35-f9bf-4d2d-a1d5-0945b967c448","name":"PC","address":"192.168.1.5"}"#,
        )
        .unwrap();
        let resolved =
            resolve_display_modal_settings(Some(&device_without_settings), || custom_global.clone());
        assert_eq!(resolved.resolution, "2560x1440");
        assert_eq!(resolved.frames_per_second, 120);
    }

    #[test]
    fn active_stream_reconfigure_updates_privacy_from_new_selection() {
        let (tx, _rx) = tokio_mpsc::unbounded_channel();
        let mut state = MatteUiState::new(PathBuf::new(), tx, false);
        let dev_id = "f2f1ef35-f9bf-4d2d-a1d5-0945b967c448".to_string();
        let device: Device = serde_json::from_str(&format!(
            r#"{{"id":"{dev_id}","name":"PC","address":"192.168.1.5","streamSettings":{{"resolution":"1920x1080","framesPerSecond":60}}}}"#
        ))
        .unwrap();
        state.devices = vec![device.clone()];
        state.selected_id = dev_id.clone();

        let reconfigure = Arc::new(ReconfigureControl::default());
        reconfigure.set_ready(true);
        state.active_reconfigure = Some(reconfigure);
        state.active_stream_dest = Some(ActiveStreamTarget {
            target: dev_id.clone(),
            app: Application {
                id: Some(1),
                name: "Desktop".to_string(),
            },
            privacy: true,
            route_id: None,
        });

        // Case 1: Was in Privacy Mode (true), user picks physical display -> privacy_target cleared -> restarts with privacy=false.
        state.privacy_target = None;
        state.draft_display = Some("phys-1".to_string());
        assert!(state.begin_reconfigure_save().is_some());
        let mut configured = device.clone();
        configured.display_id = Some("phys-1".to_string());
        let _ = state.finish_reconfigure_save(Ok(Reply::Configured(configured)));
        let finished_dest = state.active_stream_dest.take();
        let (restarted_dest, _, restarted_display) = state
            .take_pending_reconfigure_restart(
                finished_dest,
                &RecoveryPeer::for_window_test(),
                false,
            )
            .expect("should restart with updated privacy");
        assert!(!restarted_dest.privacy);
        assert_eq!(restarted_display.as_deref(), Some("phys-1"));

        // Case 2: Was non-privacy (false), user toggles Privacy Mode ON -> restarts with privacy=true.
        let reconfigure2 = Arc::new(ReconfigureControl::default());
        reconfigure2.set_ready(true);
        state.active_reconfigure = Some(reconfigure2);
        state.active_stream_dest = Some(ActiveStreamTarget {
            target: dev_id.clone(),
            app: Application {
                id: Some(1),
                name: "Desktop".to_string(),
            },
            privacy: false,
            route_id: None,
        });
        state.privacy_target = Some(dev_id.clone());
        assert!(state.begin_reconfigure_save().is_some());
        let _ = state.finish_reconfigure_save(Ok(Reply::Configured(device)));
        let finished_dest = state.active_stream_dest.take();
        let (restarted_dest, _, _) = state
            .take_pending_reconfigure_restart(
                finished_dest,
                &RecoveryPeer::for_window_test(),
                false,
            )
            .expect("should restart with privacy enabled");
        assert!(restarted_dest.privacy);
    }

    #[test]
    fn failed_host_port_update_reverts_toggle_input_dirty_and_bumps_rev() {
        let (tx, _rx) = tokio_mpsc::unbounded_channel();
        let mut state = MatteUiState::new(PathBuf::new(), tx, false);
        state.local_host.host_port = 50200;
        state.host_port_custom_enabled = false;
        state.host_port_input = "48989".to_string();
        state.host_port_dirty = true;
        let rev_before = state.host_port_toggle_rev;

        state.revert_host_port_controls();
        assert!(state.host_port_custom_enabled);
        assert_eq!(state.host_port_input, "50200");
        assert!(!state.host_port_dirty);
        assert_eq!(state.host_port_toggle_rev, rev_before + 1);

        // Falls back to DEFAULT_PORT when local_host.host_port == 0.
        state.local_host.host_port = 0;
        state.host_port_custom_enabled = true;
        state.host_port_input = "50200".to_string();
        state.host_port_dirty = true;
        state.revert_host_port_controls();
        assert!(!state.host_port_custom_enabled);
        assert_eq!(
            state.host_port_input,
            crate::devices::DEFAULT_PORT.to_string()
        );
        assert!(!state.host_port_dirty);
        assert_eq!(state.host_port_toggle_rev, rev_before + 2);
    }

    #[test]
    fn host_base_port_validation_rejects_reserved_48011_to_48013_collisions() {
        for valid in [1024u16, 47989, 48989, 65514] {
            assert!(is_valid_host_base_port(valid), "expected valid port {valid}");
        }
        for invalid in [
            1023u16, 65515, 47990, 47992, 48000, 48001, 48003, 48004, 48010, 48011, 48012, 48013,
            48016, 48018,
        ] {
            assert!(
                !is_valid_host_base_port(invalid),
                "expected invalid/colliding port {invalid}"
            );
        }
    }

    #[test]
    fn plan_b_in_window_cockpit_tokens_and_no_standalone_console() {
        let css = &*FULL_MATTE_CSS;
        for token in crate::matte_theme::PLAN_B_CSS_TOKENS {
            assert!(
                css.contains(token),
                "missing Plan B token in FULL_MATTE_CSS: {token}"
            );
        }
        assert!(css.contains(".p-bento-grid"));
        assert!(css.contains(".p-cockpit-shell"));
        assert!(css.contains(".p-host-status-bar"));
        assert!(css.contains("@media (max-width: 920px)"));

        #[component]
        fn CockpitHarness(props: HarnessProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("cockpit harness state initialized once")
            });
            rsx! {
                div {
                    InWindowSettingsCockpit { state }
                    HomeFooterBar { state }
                }
            }
        }

        let (mut s, _rx) = populated_state();
        s.navigate_to_modal(ModalKind::Settings);
        s.set_settings_scope(SettingsScope::Host);
        let props = HarnessProps {
            init: Arc::new(Mutex::new(Some(s))),
            render_menu: false,
            render_modal: false,
        };
        let mut dom = VirtualDom::new_with_props(CockpitHarness, props);
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        // 3-region Bento Cockpit structure matches master_2
        assert!(collector.has_class("p-cockpit-shell"));
        assert!(collector.has_class("p-host-status-bar"));
        assert!(collector.has_class("p-bento-grid"));
        assert!(collector.has_class("p-bento-display"));
        assert!(collector.has_class("p-bento-security"));
        assert!(collector.has_class("p-bento-engine"));

        // NO redundant inner status grid or duplicate back button
        assert!(
            !collector.has_class("p-host-status-grid"),
            "InWindowSettingsCockpit must not render redundant inner p-host-status-grid"
        );
        assert!(
            !collector.has_class("p-topbar-back"),
            "InWindowSettingsCockpit must not render a duplicate back button"
        );
        assert!(
            !collector.has_text("← 返回设备"),
            "InWindowSettingsCockpit must not duplicate ← 返回设备"
        );

        // NO literal developer text or stale tab names
        for forbidden in [
            "Plan B",
            "驾驶舱",
            "同窗无缝切换",
            "客户端设置",
            "被控端设置",
            "安全与授权",
            "显示与运行",
            "网络与端口",
            "全部被控端与引擎设置",
        ] {
            assert!(
                !collector.has_text(forbidden),
                "Bento Cockpit must not contain old/developer text: {forbidden}"
            );
        }

        // Clean 5-tab bar directly under top status bar
        for tab_label in [
            "概览与安全",
            "视频与编码",
            "显示与音频",
            "网络与传输",
            "文件与服务",
        ] {
            assert!(
                collector.has_text(tab_label),
                "missing Host Cockpit tab label: {tab_label}"
            );
        }

        // Every Bento interactive control is rendered & wired
        for act in [
            "bento-copy-invite",
            "bento-qr",
            "bento-service-toggle",
            "bento-vdd-isolation",
            "bento-static-10hz",
            "bento-default-display",
            "bento-encoder-auto",
            "bento-encoder-nvenc",
            "bento-encoder-qsv",
            "bento-encoder-software",
            "bento-device-action",
            "bento-edit-password",
            "bento-lock-wake",
            "bento-audio-route",
            "bento-vigem-status",
            "bento-p2p",
            "bento-autostart",
            "bento-check-update",
            "bento-client-prefs",
        ] {
            assert!(
                collector.has_data_act(act),
                "missing Bento interactive control data-act={act}"
            );
        }

        // Verify HostPassword modal and Client scope in-window render cleanly without panic
        let (mut ms, _rx) = populated_state();
        ms.modal = ModalKind::HostPassword;
        render_harness(ms, false, true);

        let (mut cs, _rx) = populated_state();
        cs.modal = ModalKind::Settings;
        cs.settings_scope = SettingsScope::Client;
        let client_dom = render_and_collect_classes(cs, false, true);
        assert!(client_dom.has_class("p-cockpit-client-card"));
        assert!(!client_dom.has_class("pl-modal-backdrop"));
        assert!(!client_dom.has_text("客户端设置"));
        assert!(!client_dom.has_text("被控端设置"));
        assert!(client_dom.has_text("画面与连接"));
    }

    #[test]
    fn bento_cockpit_control_clicks_update_state() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _enter = rt.enter();
        dioxus::html::set_event_converter(Box::new(dioxus::html::SerializedHtmlEventConverter));
        #[derive(Clone)]
        struct ClickHarnessProps {
            init: Arc<Mutex<Option<MatteUiState>>>,
            probe: Arc<Mutex<Option<Signal<MatteUiState>>>>,
        }
        impl PartialEq for ClickHarnessProps {
            fn eq(&self, _other: &Self) -> bool {
                false
            }
        }

        #[component]
        fn ClickHarness(props: ClickHarnessProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("click harness state initialized once")
            });
            *props.probe.lock().unwrap() = Some(state);
            rsx! {
                div {
                    InWindowSettingsCockpit { state }
                }
            }
        }

        let (mut s, _rx) = populated_state();
        s.navigate_to_modal(ModalKind::Settings);
        s.set_settings_scope(SettingsScope::Host);
        let probe: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
        let props = ClickHarnessProps {
            init: Arc::new(Mutex::new(Some(s))),
            probe: probe.clone(),
        };
        let mut dom = VirtualDom::new_with_props(ClickHarness, props);
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        // Verify every click listener is registered in the VirtualDom
        let click_ids: Vec<dioxus::dioxus_core::ElementId> = collector
            .event_listeners
            .iter()
            .filter(|(name, _)| *name == "click")
            .map(|(_, id)| *id)
            .collect();
        assert!(
            click_ids.len() >= 10,
            "expected >= 10 click listeners in Bento Cockpit, found {}",
            click_ids.len()
        );

        let change_ids: Vec<dioxus::dioxus_core::ElementId> = collector
            .event_listeners
            .iter()
            .filter(|(name, _)| *name == "change")
            .map(|(_, id)| *id)
            .collect();
        assert!(
            change_ids.len() >= 8,
            "expected >= 8 change listeners (toggles + dropdowns) in Bento Cockpit, found {}",
            change_ids.len()
        );

        let rt = tokio::runtime::Runtime::new().unwrap();
        let _enter = rt.enter();
        dioxus::html::set_event_converter(Box::new(dioxus::html::SerializedHtmlEventConverter));
        let make_click = || {
            dioxus::dioxus_core::Event::new(
                std::rc::Rc::new(dioxus::html::PlatformEventData::new(Box::new(
                    dioxus::html::SerializedMouseData::default(),
                ))) as std::rc::Rc<dyn std::any::Any>,
                true,
            )
        };

        // Dispatch real click event on `bento-encoder-nvenc` and confirm state mutates
        let nvenc_id = *collector
            .act_element_ids
            .get("bento-encoder-nvenc")
            .expect("bento-encoder-nvenc element id");
        dom.runtime().handle_event("click", make_click(), nvenc_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            assert_eq!(sig.read().host_encoder_mode, "nvenc");
            assert_eq!(sig.read().draft_settings.video_codec, "hevc");
        });

        // Dispatch real click event on `bento-edit-password` -> opens HostPassword modal
        let pwd_id = *collector
            .act_element_ids
            .get("bento-edit-password")
            .expect("bento-edit-password element id");
        dom.runtime().handle_event("click", make_click(), pwd_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            assert_eq!(sig.read().modal, ModalKind::HostPassword);
        });

        // Dispatch real click event on `bento-client-prefs` -> stays in unified in-window Settings with Client scope
        let prefs_id = *collector
            .act_element_ids
            .get("bento-client-prefs")
            .expect("bento-client-prefs element id");
        dom.runtime().handle_event("click", make_click(), prefs_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            assert_eq!(sig.read().modal, ModalKind::Settings);
            assert_eq!(sig.read().settings_scope, SettingsScope::Client);
        });

        // Switch back to Host scope via the in-window segmented pill (`cockpit-scope-host`)
        let scope_host_id = *collector
            .act_element_ids
            .get("cockpit-scope-host")
            .expect("cockpit-scope-host element id");
        dom.runtime().handle_event("click", make_click(), scope_host_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            assert_eq!(sig.read().modal, ModalKind::Settings);
            assert_eq!(sig.read().settings_scope, SettingsScope::Host);
        });
    }

    #[test]
    fn home_host_card_cockpit_button_routes_to_in_window_settings() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _enter = rt.enter();
        dioxus::html::set_event_converter(Box::new(dioxus::html::SerializedHtmlEventConverter));

        #[derive(Clone)]
        struct HomeCardProps {
            init: Arc<Mutex<Option<MatteUiState>>>,
            probe: Arc<Mutex<Option<Signal<MatteUiState>>>>,
        }
        impl PartialEq for HomeCardProps {
            fn eq(&self, _other: &Self) -> bool {
                false
            }
        }

        #[component]
        fn HomeCardHarness(props: HomeCardProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("home card state initialized once")
            });
            *props.probe.lock().unwrap() = Some(state);
            rsx! {
                div {
                    HomeHostCard { state }
                }
            }
        }

        let (s, _rx) = populated_state();
        let probe: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
        let mut dom = VirtualDom::new_with_props(
            HomeCardHarness,
            HomeCardProps {
                init: Arc::new(Mutex::new(Some(s))),
                probe: probe.clone(),
            },
        );
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        let btn_id = *collector
            .act_element_ids
            .get("home-host-cockpit")
            .expect("home-host-cockpit button id");
        let click = dioxus::dioxus_core::Event::new(
            std::rc::Rc::new(dioxus::html::PlatformEventData::new(Box::new(
                dioxus::html::SerializedMouseData::default(),
            ))) as std::rc::Rc<dyn std::any::Any>,
            true,
        );
        dom.runtime().handle_event("click", click, btn_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            assert_eq!(sig.read().modal, ModalKind::Settings);
            assert_eq!(sig.read().settings_scope, SettingsScope::Host);
        });
    }

    #[test]
    fn proactive_password_prompt_opens_modal_when_no_password() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _enter = rt.enter();
        dioxus::html::set_event_converter(Box::new(dioxus::html::SerializedHtmlEventConverter));

        #[derive(Clone)]
        struct NoPwdProps {
            init: Arc<Mutex<Option<MatteUiState>>>,
            probe: Arc<Mutex<Option<Signal<MatteUiState>>>>,
        }
        impl PartialEq for NoPwdProps {
            fn eq(&self, _other: &Self) -> bool {
                false
            }
        }

        #[component]
        fn NoPwdHarness(props: NoPwdProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("no-pwd state initialized once")
            });
            *props.probe.lock().unwrap() = Some(state);
            rsx! {
                div {
                    InWindowSettingsCockpit { state }
                }
            }
        }

        let (mut s, _rx) = populated_state();
        s.local_host.has_password = false;
        s.local_host.enabled = false;
        s.local_host.link = None;
        s.navigate_to_modal(ModalKind::Settings);
        s.set_settings_scope(SettingsScope::Host);

        let probe: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
        let mut dom = VirtualDom::new_with_props(
            NoPwdHarness,
            NoPwdProps {
                init: Arc::new(Mutex::new(Some(s))),
                probe: probe.clone(),
            },
        );
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        let copy_id = *collector
            .act_element_ids
            .get("bento-copy-invite")
            .expect("bento-copy-invite element id");
        let click = dioxus::dioxus_core::Event::new(
            std::rc::Rc::new(dioxus::html::PlatformEventData::new(Box::new(
                dioxus::html::SerializedMouseData::default(),
            ))) as std::rc::Rc<dyn std::any::Any>,
            true,
        );
        dom.runtime().handle_event("click", click, copy_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            let st = sig.read();
            assert_eq!(st.modal, ModalKind::HostPassword);
            assert!(st.local_host_error.contains("请先设置本机访问密码"));
        });
    }

    #[test]
    fn localize_host_error_translates_all_backend_errors() {
        let cases = [
            "Host password is required for this operation.",
            "Current password is required.",
            "Password must be 8 to 128 characters without control characters.",
            "Too many failed password attempts. Please wait 60 seconds and try again.",
            "Invalid password",
            "Host password is incorrect.",
            "No host password is configured.",
        ];
        for raw in cases {
            let zh = localize_host_error(raw, Locale::ZhCn);
            assert!(
                !zh.is_ascii(),
                "Chinese locale must localize backend error '{raw}', got '{zh}'"
            );
            let en = localize_host_error(raw, Locale::EnUs);
            assert!(!en.is_empty());
            assert!(en.is_ascii());
        }
    }

    #[test]
    fn stale_apps_reply_is_discarded_when_selected_host_changes_in_flight() {
        let (mut s, _rx) = populated_state();
        let target_a = s.devices[0].target().to_owned();
        let target_b = s.devices[1].target().to_owned();
        s.selected_id = target_a.clone();
        s.apps.clear();
        s.app_host_id = None;
        s.apps_target = None;
        s.modal = ModalKind::None;
        s.apps_request_target = Some(target_a.clone());

        // User switches from Host A to Host B while Host A's app list is still in flight.
        s.selected_id = target_b.clone();
        let req = s.apps_request_target.take();
        let applied = s.apply_apps_reply(
            req,
            "host-a-id".to_string(),
            vec![Application {
                name: "Host A Only App".to_string(),
                id: Some(99),
            }],
        );
        assert!(
            !applied,
            "stale app-list reply for Host A must be discarded after switching to Host B"
        );
        assert_eq!(s.modal, ModalKind::None);
        assert!(s.apps.is_empty());
        assert_eq!(s.app_host_id, None);
        assert_eq!(s.apps_target, None);

        // When Host A is still selected, the response applies and binds the modal to Host A.
        s.selected_id = target_a.clone();
        let applied_a = s.apply_apps_reply(
            Some(target_a.clone()),
            "host-a-id".to_string(),
            vec![Application {
                name: "Host A Only App".to_string(),
                id: Some(99),
            }],
        );
        assert!(applied_a);
        assert_eq!(s.modal, ModalKind::Apps);
        assert_eq!(s.apps_target.as_deref(), Some(target_a.as_str()));
        assert_eq!(s.app_host_id.as_deref(), Some("host-a-id"));

        // Even if selected_id later changes while the Apps modal is open, launch/stop actions
        // remain bound to Host A rather than silently targeting Host B.
        s.selected_id = target_b;
        assert_eq!(s.apps_modal_target(), target_a);
        assert_eq!(
            s.apps_modal_device().map(|d| d.name.as_str()),
            Some("工作站 A")
        );
    }

    #[test]
    fn host_bento_renders_all_authorized_devices_without_four_device_cap() {
        let (mut s, _rx) = populated_state();
        s.auth_devices = (1..=6)
            .map(|i| AuthorizedDeviceSummary {
                fingerprint: format!("{i:064x}"),
                name: format!("Paired Device #{i}"),
                trusted: i % 2 == 0,
                last_connected: "2026-12-12T10:00:00Z".to_string(),
            })
            .collect();
        s.modal = ModalKind::Settings;
        s.settings_scope = SettingsScope::Host;

        #[component]
        fn BentoHarness(props: HarnessProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("bento state initialized once")
            });
            rsx! {
                div {
                    InWindowSettingsCockpit { state }
                }
            }
        }

        let props = HarnessProps {
            init: Arc::new(Mutex::new(Some(s))),
            render_menu: false,
            render_modal: false,
        };
        let mut dom = VirtualDom::new_with_props(BentoHarness, props);
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        let rendered_text = collector.texts.join("\n");
        for i in 1..=6 {
            let expected = format!("Paired Device #{i}");
            assert!(
                rendered_text.contains(&expected),
                "host bento must render all authorized devices without 4-device truncation; missing {expected}"
            );
        }
    }

    #[test]
    fn declined_authorized_device_removal_does_not_report_success_notice() {
        let declined = settings::AuthorizedDeviceChange {
            devices: Vec::new(),
            declined: true,
        };
        let notice = resolve_authorized_device_change_notice(&declined, "已移除该设备授权");
        assert_ne!(notice, "已移除该设备授权");
        assert_eq!(notice, "已取消本机确认");

        let confirmed = settings::AuthorizedDeviceChange {
            devices: Vec::new(),
            declined: false,
        };
        let ok_notice = resolve_authorized_device_change_notice(&confirmed, "已移除该设备授权");
        assert_eq!(ok_notice, "已移除该设备授权");
    }

    #[test]
    fn host_settings_five_tabs_render_bento_grid_and_respond_to_clicks() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _enter = rt.enter();
        dioxus::html::set_event_converter(Box::new(dioxus::html::SerializedHtmlEventConverter));

        #[derive(Clone)]
        struct HostTabHarnessProps {
            init: Arc<Mutex<Option<MatteUiState>>>,
            probe: Arc<Mutex<Option<Signal<MatteUiState>>>>,
        }
        impl PartialEq for HostTabHarnessProps {
            fn eq(&self, _other: &Self) -> bool {
                false
            }
        }

        #[component]
        fn HostTabHarness(props: HostTabHarnessProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("host tab harness state initialized once")
            });
            *props.probe.lock().unwrap() = Some(state);
            rsx! {
                div {
                    { render_host_settings_body(state) }
                }
            }
        }

        let make_click = || {
            dioxus::dioxus_core::Event::new(
                std::rc::Rc::new(dioxus::html::PlatformEventData::new(Box::new(
                    dioxus::html::SerializedMouseData::default(),
                ))) as std::rc::Rc<dyn std::any::Any>,
                true,
            )
        };

        let (mut s, _rx) = populated_state();
        s.modal = ModalKind::Settings;
        s.settings_scope = SettingsScope::Host;
        s.host_tab = HostSettingsTab::Security;
        s.local_host.installed = true;
        s.local_host.ready = true;
        s.local_host.companion_listening = true;

        let probe: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
        let mut dom = VirtualDom::new_with_props(
            HostTabHarness,
            HostTabHarnessProps {
                init: Arc::new(Mutex::new(Some(s))),
                probe: probe.clone(),
            },
        );
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        // Verify 2-column Bento grid CSS class and all 5 tab buttons exist
        assert!(collector.has_class("p-host-bento-grid"));
        for tab_act in [
            "host-tab-security",
            "host-tab-video",
            "host-tab-display",
            "host-tab-network",
            "host-tab-files",
        ] {
            assert!(
                collector.has_data_act(tab_act),
                "missing host tab button data-act={tab_act}"
            );
        }

        // Click through every tab and verify host_tab transitions cleanly
        for (act, expected_tab) in [
            ("host-tab-video", HostSettingsTab::VideoEncoder),
            ("host-tab-display", HostSettingsTab::DisplayRuntime),
            ("host-tab-network", HostSettingsTab::Network),
            ("host-tab-files", HostSettingsTab::FilesService),
            ("host-tab-security", HostSettingsTab::Security),
        ] {
            let id = *collector
                .act_element_ids
                .get(act)
                .unwrap_or_else(|| panic!("missing element id for {act}"));
            dom.runtime().handle_event("click", make_click(), id);
            let _ = dom.render_immediate_to_vec();
            dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
                let sig = probe.lock().unwrap().expect("signal captured");
                assert_eq!(sig.read().host_tab, expected_tab);
            });
        }

        // Verify key controls inside each tab when rendered directly
        for (tab, required_acts) in [
            (
                HostSettingsTab::VideoEncoder,
                vec![
                    "host-engine-capture",
                    "host-engine-encoder",
                    "host-engine-hevc",
                    "host-engine-av1",
                    "host-save-engine-video",
                    "host-save-restart-engine",
                ],
            ),
            (
                HostSettingsTab::DisplayRuntime,
                vec!["host-engine-stream-audio"],
            ),
            (
                HostSettingsTab::Network,
                vec!["host-engine-upnp", "host-save-engine-net"],
            ),
            (
                HostSettingsTab::FilesService,
                vec!["host-save-file-inbox", "host-restart-engine"],
            ),
        ] {
            let (mut ts, _rx) = populated_state();
            ts.modal = ModalKind::Settings;
            ts.settings_scope = SettingsScope::Host;
            ts.host_tab = tab;
            ts.local_host.installed = true;
            ts.local_host.ready = true;
            let p2: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
            let mut d2 = VirtualDom::new_with_props(
                HostTabHarness,
                HostTabHarnessProps {
                    init: Arc::new(Mutex::new(Some(ts))),
                    probe: p2,
                },
            );
            let mut c2 = MutationAttrCollector::default();
            d2.rebuild(&mut c2);
            assert!(c2.has_class("p-host-bento-grid"));
            for act in required_acts {
                assert!(
                    c2.has_data_act(act),
                    "tab {tab:?} missing expected control data-act={act}"
                );
            }
        }
    }

    #[test]
    fn bento_qr_auto_enables_invite_and_no_password_prompts_jump_to_security() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _enter = rt.enter();
        dioxus::html::set_event_converter(Box::new(dioxus::html::SerializedHtmlEventConverter));

        #[derive(Clone)]
        struct QrHarnessProps {
            init: Arc<Mutex<Option<MatteUiState>>>,
            probe: Arc<Mutex<Option<Signal<MatteUiState>>>>,
            show_modal: bool,
        }
        impl PartialEq for QrHarnessProps {
            fn eq(&self, _other: &Self) -> bool {
                false
            }
        }

        #[component]
        fn QrHarness(props: QrHarnessProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("qr harness state initialized once")
            });
            *props.probe.lock().unwrap() = Some(state);
            rsx! {
                div {
                    if props.show_modal {
                        ModalOverlay { state }
                    } else {
                        InWindowSettingsCockpit { state }
                    }
                }
            }
        }

        let make_click = || {
            dioxus::dioxus_core::Event::new(
                std::rc::Rc::new(dioxus::html::PlatformEventData::new(Box::new(
                    dioxus::html::SerializedMouseData::default(),
                ))) as std::rc::Rc<dyn std::any::Any>,
                true,
            )
        };

        // Case 1: has_password = true, link = None, busy = false -> clicking bento-qr navigates to HostInviteQr & sets local_host_busy = true
        let (mut s, _rx) = populated_state();
        s.modal = ModalKind::Settings;
        s.settings_scope = SettingsScope::Host;
        s.host_tab = HostSettingsTab::Security;
        s.local_host.has_password = true;
        s.local_host.link = None;
        s.local_host_busy = false;
        let probe: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
        let mut dom = VirtualDom::new_with_props(
            QrHarness,
            QrHarnessProps {
                init: Arc::new(Mutex::new(Some(s))),
                probe: probe.clone(),
                show_modal: false,
            },
        );
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        let qr_id = *collector
            .act_element_ids
            .get("bento-qr")
            .expect("bento-qr element id");
        dom.runtime().handle_event("click", make_click(), qr_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            let st = sig.read();
            assert_eq!(st.modal, ModalKind::HostInviteQr);
            assert!(
                st.local_host_busy,
                "clicking bento-qr with password & no link must auto-enable invite in background"
            );
        });

        // Case 2: HostInviteQr when !has_password -> shows Chinese prompt + 1-click button to jump to Security password box
        let (mut s2, _rx2) = populated_state();
        s2.modal = ModalKind::HostInviteQr;
        s2.local_host.has_password = false;
        s2.local_host.link = None;
        s2.settings_scope = SettingsScope::Client;
        s2.host_tab = HostSettingsTab::Network;
        let probe2: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
        let mut dom2 = VirtualDom::new_with_props(
            QrHarness,
            QrHarnessProps {
                init: Arc::new(Mutex::new(Some(s2))),
                probe: probe2.clone(),
                show_modal: true,
            },
        );
        let mut collector2 = MutationAttrCollector::default();
        dom2.rebuild(&mut collector2);

        assert!(
            collector2.has_text("请先设置本机连接密码"),
            "HostInviteQr without password must show localized Chinese prompt"
        );
        let goto_id = *collector2
            .act_element_ids
            .get("qr-goto-set-password")
            .expect("qr-goto-set-password button id");
        dom2.runtime().handle_event("click", make_click(), goto_id);
        let _ = dom2.render_immediate_to_vec();

        dom2.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe2.lock().unwrap().expect("signal captured");
            let st = sig.read();
            assert_eq!(st.modal, ModalKind::Settings);
            assert_eq!(st.settings_scope, SettingsScope::Host);
            assert_eq!(st.host_tab, HostSettingsTab::Security);
        });
    }

    #[test]
    fn host_cockpit_zero_duplicate_cards_across_tabs() {
        // Tab 1 (概览与安全): each paired device appears exactly ONCE (no duplicate 已授权设备 card)
        let (mut s, _rx) = populated_state();
        s.modal = ModalKind::Settings;
        s.settings_scope = SettingsScope::Host;
        s.host_tab = HostSettingsTab::Security;
        s.auth_devices = vec![AuthorizedDeviceSummary {
            fingerprint: "deadbeef".to_string(),
            name: "Unique-Client-MacBook".to_string(),
            trusted: true,
            last_connected: "2026-12-14T00:00:00Z".to_string(),
        }];
        let c1 = render_and_collect_classes(s, false, true);
        let device_occurrences = c1
            .texts
            .iter()
            .filter(|t| t.contains("Unique-Client-MacBook"))
            .count();
        assert_eq!(
            device_occurrences, 1,
            "paired device must appear exactly ONCE in Tab 1 (zero duplicate device list)"
        );
        assert!(c1.has_class("p-bento-grid"));
        assert!(!c1.has_class("p-host-status-grid"));

        // Tab 2 (视频与编码): Hero Bento is NOT duplicated above video cards
        let (mut s2, _rx2) = populated_state();
        s2.modal = ModalKind::Settings;
        s2.settings_scope = SettingsScope::Host;
        s2.host_tab = HostSettingsTab::VideoEncoder;
        let c2 = render_and_collect_classes(s2, false, true);
        assert!(
            !c2.has_class("p-bento-grid"),
            "Hero Bento must only appear on Tab 1 (概览与安全), not duplicated on Tab 2"
        );
        assert!(c2.has_data_act("host-engine-encoder"));
    }
}

fn parse_rendezvous_servers_input(raw: &str) -> Result<Vec<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("official")
        || trimmed.eq_ignore_ascii_case("default")
    {
        return Ok(piulink_host_core::access_authority::default_rendezvous_servers());
    }
    let mut valid = Vec::new();
    for part in raw.split(['\n', '\r', ',', ';']) {
        if let Some(normalized) =
            piulink_host_core::access_authority::normalize_rendezvous_server(part)
        {
            if !valid.contains(&normalized) {
                valid.push(normalized);
            }
        }
    }
    if valid.is_empty() {
        Err("未识别到有效的打洞服务器地址，请每行输入一个以 https:// 开头的地址（如 https://atipiu.org:8443/piulink/）。".to_string())
    } else {
        Ok(valid)
    }
}

fn render_rendezvous_servers_section(mut state: Signal<MatteUiState>) -> Element {
    let (servers_input, feedback, err_text, exe_path, host_installed, tx) = {
        let s = state.read();
        (
            s.rendezvous_servers_input.clone(),
            s.rendezvous_servers_feedback.clone(),
            s.rendezvous_servers_error.clone(),
            s.exe_path.clone(),
            s.local_host.installed,
            s.tx.clone(),
        )
    };
    let exe_save = exe_path.clone();
    let tx_save = tx.clone();
    let exe_reset = exe_path;
    let tx_reset = tx;

    rsx! {
        section { class: "p-modal-group",
            div { class: "p-modal-group-title", "打洞服务器（支持多个，每行一个，并发优先取最快）" }
            p { class: "p-note", style: "margin-top: 0;",
                "输入 https://主机[:端口] 或 https://主机[:端口]/piulink/（每行一个）。主控与被控端共享此列表，连接时并发测速，谁先通就用谁。"
            }
            textarea {
                class: "p-field",
                rows: "3",
                style: "width: 100%; min-height: 76px; font-family: Consolas, 'Cascadia Mono', monospace; font-size: 12.5px; line-height: 1.5; resize: vertical; box-sizing: border-box;",
                placeholder: "https://47.93.41.226:8443/piulink/\nhttps://atipiu.org:8443/piulink/",
                value: "{servers_input}",
                oninput: move |e| {
                    let mut st = state.write();
                    st.rendezvous_servers_input = e.value();
                    st.rendezvous_servers_error.clear();
                    st.rendezvous_servers_feedback.clear();
                },
            }
            div {
                style: "display: flex; align-items: center; gap: 8px; margin-top: 8px; flex-wrap: wrap;",
                button {
                    r#type: "button",
                    class: "p-btn p-secondary",
                    "data-act": "save-rendezvous-servers",
                    onclick: move |_| {
                        let raw = state.read().rendezvous_servers_input.clone();
                        let parsed = match parse_rendezvous_servers_input(&raw) {
                            Ok(list) => list,
                            Err(err) => {
                                let mut st = state.write();
                                st.rendezvous_servers_feedback.clear();
                                st.rendezvous_servers_error = err;
                                return;
                            }
                        };
                        match crate::devices::save_rendezvous_servers(&parsed) {
                            Ok(saved) => {
                                let msg = format!("已保存 {} 个打洞服务器，主控与被控端并发优先生效。", saved.len());
                                {
                                    let mut st = state.write();
                                    st.rendezvous_servers_input = saved.join("\n");
                                    st.rendezvous_servers_error.clear();
                                    st.rendezvous_servers_feedback = msg.clone();
                                }
                                announce(state, msg);
                                if host_installed {
                                    let exe = exe_save.clone();
                                    let tx = tx_save.clone();
                                    std::thread::spawn(move || {
                                        let stop = AtomicBool::new(false);
                                        let result = settings::set_local_rendezvous_servers(&exe, saved, &stop);
                                        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                            kind: HostUpdateKind::General,
                                            result,
                                            notice: "打洞服务器列表已同步到本机被控服务",
                                            clear_passwords: false,
                                        });
                                    });
                                }
                            }
                            Err(err) => {
                                let mut st = state.write();
                                st.rendezvous_servers_feedback.clear();
                                st.rendezvous_servers_error = err;
                            }
                        }
                    },
                    "保存"
                }
                button {
                    r#type: "button",
                    class: "p-btn p-ghost",
                    "data-act": "reset-rendezvous-servers",
                    onclick: move |_| {
                        let defaults = piulink_host_core::access_authority::default_rendezvous_servers();
                        match crate::devices::save_rendezvous_servers(&defaults) {
                            Ok(saved) => {
                                let msg = format!("已恢复默认打洞服务器（共 {} 个节点）。", saved.len());
                                {
                                    let mut st = state.write();
                                    st.rendezvous_servers_input = saved.join("\n");
                                    st.rendezvous_servers_error.clear();
                                    st.rendezvous_servers_feedback = msg.clone();
                                }
                                announce(state, msg);
                                if host_installed {
                                    let exe = exe_reset.clone();
                                    let tx = tx_reset.clone();
                                    std::thread::spawn(move || {
                                        let stop = AtomicBool::new(false);
                                        let result = settings::set_local_rendezvous_servers(&exe, saved, &stop);
                                        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                            kind: HostUpdateKind::General,
                                            result,
                                            notice: "已恢复默认打洞服务器并同步到本机被控服务",
                                            clear_passwords: false,
                                        });
                                    });
                                }
                            }
                            Err(err) => {
                                let mut st = state.write();
                                st.rendezvous_servers_feedback.clear();
                                st.rendezvous_servers_error = err;
                            }
                        }
                    },
                    "恢复默认"
                }
            }
            if !feedback.is_empty() {
                p { class: "p-note", style: "margin-top: 6px; margin-bottom: 0;", "{feedback}" }
            }
            if !err_text.is_empty() {
                p { class: "p-form-error", "{err_text}" }
            }
        }
    }
}

fn is_valid_host_base_port(port: u16) -> bool {
    if !(crate::devices::MIN_CUSTOM_PORT..=crate::devices::MAX_CUSTOM_PORT).contains(&port) {
        return false;
    }
    let p = i32::from(port);
    let derived = [p, p - 5, p + 1, p + 9, p + 10, p + 11, p + 21];
    !derived.iter().any(|&d| (48011..=48013).contains(&d))
}

fn resolve_display_modal_settings(
    device: Option<&Device>,
    fallback: impl FnOnce() -> StreamSettings,
) -> StreamSettings {
    device
        .and_then(|d| d.stream_settings.clone())
        .unwrap_or_else(fallback)
}
