use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc as std_mpsc, Arc};

use dioxus::prelude::*;
use tokio::sync::mpsc as tokio_mpsc;
use zeroize::{Zeroize, Zeroizing};
use uuid::Uuid;

use crate::commands::{
    Answer, Application, Device, Display, Prompt, Reply, StreamSettings,
};
use crate::devices::routes::RouteInfo;
use crate::matte_theme::full_theme_css;
use crate::native_files::FileReceiver;
use crate::settings::{self, AuthorizedDeviceSummary, LocalHostPoll, LocalHostSummary, UpdateRelease};
use crate::ssh::{HostKeyPin, Profile as SshProfile};
use crate::stream::ReconfigureControl;
use crate::window::qr_import;

use super::actions::*;
use super::state::*;

pub(super) static FULL_MATTE_CSS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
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
    css.push_str(super::v66_css::V66_DESIGN_CSS);
    css.push_str(super::ai_drawer::AI_DRAWER_CSS);
    css
});

pub(super) const EMBEDDED_ICO: &[u8] = include_bytes!("../../../../../assets/brand/exports/windows/piulink-host.ico");

pub(super) const URL_GITHUB_REPO: &str = "https://github.com/ATIpiu/PiuLink-Community";
pub(super) const URL_OFFICIAL_DOWNLOAD: &str = "https://blog.atipiu.org/piulink/";
pub(super) const URL_QQ_GROUP: &str = "https://blog.atipiu.org/piulink/#community";
pub(super) const URL_GITHUB_ISSUES: &str = "https://github.com/ATIpiu/PiuLink-Community/issues/new/choose";
pub(super) const URL_BLOG: &str = "https://blog.atipiu.org/";
pub(super) const URL_BILIBILI: &str = "https://space.bilibili.com/113593166";
pub(super) const URL_XHS: &str = "https://www.xiaohongshu.com/user/profile/63610722000000001f01b8ac";
pub(super) const URL_DOUYIN: &str = "https://www.douyin.com/user/MS4wLjABAAAAd4xTU3Y2zf-oWyxOcxvolhVusGsPYqmAVfRIlDwt38hJ6WEefz0eEJCE34MAHEtr";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AppFilter {
    All,
    Recent,
    Favorites,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingsScope {
    Client,
    Host,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Locale {
    ZhCn,
    EnUs,
}

pub(super) fn current_ui_locale(s: &MatteUiState) -> Locale {
    let selected = s.host_languages.selected.trim();
    if !selected.is_empty() && !selected.eq_ignore_ascii_case("system") {
        let resolved = piulink_matte_ui::i18n::resolve_language(selected);
        return if resolved.code.starts_with("zh") {
            Locale::ZhCn
        } else {
            Locale::EnUs
        };
    }
    Locale::ZhCn
}

pub(super) fn localize_host_error(msg: &str, locale: Locale) -> String {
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

pub(super) fn prompt_set_host_password_first(mut state: Signal<MatteUiState>, for_device_trust: bool) {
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
        st.host_pwd_confirm_disconnect = st.local_host.active_stream_count > 0;
        st.public_toggle_rev = st.public_toggle_rev.saturating_add(1);
        st.navigate_to_modal(ModalKind::HostPassword);
        msg
    };
    announce(state, prompt);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HostSettingsTab {
    Security,
    VideoEncoder,
    DisplayRuntime,
    Network,
    FilesService,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsTab {
    Stream,
    Input,
    Appearance,
    Diagnostics,
    Updates,
    Community,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NewConnTab {
    Invite,
    Manual,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ModalKind {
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
    SelfStreamConfirm {
        target: String,
        name: String,
        app_name: Option<String>,
        app_id: Option<u32>,
    },
    HostInviteQr,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TransferStatus {
    Sending,
    Done,
    Failed,
}

#[derive(Clone)]
pub(super) struct TransferItem {
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) detail: String,
    pub(super) progress: f64,
    pub(super) status: TransferStatus,
    pub(super) cancel: Arc<AtomicBool>,
}

pub(super) struct PendingPrompt {
    pub(super) serial: u64,
    pub(super) prompt: Prompt,
    pub(super) reply: Option<std_mpsc::Sender<Answer>>,
    pub(super) password_input: Zeroizing<String>,
    pub(super) remember_password: bool,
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

pub(super) struct ActiveFileReceiver {
    pub(super) listener: FileReceiver,
    pub(super) route: Option<crate::invite::Route>,
    pub(super) target: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HostUpdateKind {
    General,
    Password,
    Public,
    Port,
}

pub(super) enum RouteOpResult {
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
    Renamed {
        routes: Vec<RouteInfo>,
    },
    FixedChanged {
        fixed: bool,
    },
}

pub(super) enum UiEvent {
    OpenHostAccess,
    ExitFromTray,
    DevicesLoaded(Result<Vec<Device>, String>),
    DeviceReachability {
        target: String,
        online: bool,
    },
    RefreshSelectedDraft {
        target: String,
    },
    PlayerPrefsSynced {
        target: String,
        device_id: String,
        display_mode: Option<String>,
        key_mode: Option<String>,
        hud_mode: Option<String>,
    },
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
    RemoteRootsLoaded {
        serial: u64,
        target: String,
        result: Result<Vec<crate::native_files::RemoteRootEntry>, String>,
    },
    RemoteDirLoaded {
        serial: u64,
        target: String,
        result: Result<crate::native_files::RemoteDirectoryListing, String>,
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
    LogsLoaded(u64, Result<String, String>),
    QosProbeFinished(String),
    DiagnosticsPreviewReady(String, Result<String, String>),
    DiagnosticsUploaded(Result<String, String>),
    SkillExported(Result<Option<String>, String>),
    TransferFilesPicked {
        target: String,
        paths: Result<Vec<PathBuf>, String>,
    },
    AnnouncementsLoaded(Vec<piulink_tunnel::updates::AnnouncementItem>),
    UpdateChecked(Result<Option<UpdateRelease>, String>),
    BackgroundUpdateChecked(UpdateRelease),
    UpdatePrepared(Result<(String, settings::PreparedUpdate), String>),
    UpdateOpened(Result<(), String>),
    HostCodecModesLoaded {
        device_key: String,
        codec_modes: Option<u32>,
        gamepad_modes: Option<Vec<&'static str>>,
        displays: Option<Vec<Display>>,
        host_name: Option<String>,
    },
    AiBackendsProbed(crate::ai_assist::ProbeReport),
    AiTurnFinished {
        serial: u64,
        result: Result<crate::ai_assist::AssistTurnResponse, String>,
    },
    AiCommandExecuted {
        msg_id: u64,
        cmd: String,
        result: Result<crate::ai_assist::CommandExecutionResult, String>,
    },
}

#[derive(Clone, Debug)]
pub(super) struct ActiveStreamTarget {
    pub(super) target: String,
    pub(super) app: Application,
    pub(super) privacy: bool,
    pub(super) route_id: Option<Uuid>,
}

#[derive(Clone)]
pub(super) struct ConcurrentStream {
    pub(super) serial: u64,
    pub(super) dest: ActiveStreamTarget,
    pub(super) running: Arc<AtomicBool>,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) reconfigure: Arc<ReconfigureControl>,
}

pub(super) enum PendingReconfigure {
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

pub(super) const DEFAULT_RESOLUTIONS: &[&str] = &[
    "1280x720",
    "1366x768",
    "1440x900",
    "1600x900",
    "1920x1080",
    "1920x1200",
    "2560x1440",
    "2560x1600",
    "3440x1440",
    "3840x2160",
    "5120x2880",
    "7680x4320",
];
pub(super) const DEFAULT_FPS_OPTIONS: &[u16] = &[30, 60, 90, 120, 144, 165];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ResolvedDisplayCapabilities {
    pub(super) active_display: Option<Display>,
    pub(super) resolutions: Vec<String>,
    pub(super) fps_options: Vec<u16>,
    pub(super) scale_options: Vec<u16>,
    pub(super) supports_display_scaling: bool,
    pub(super) display_scaling_note: Option<&'static str>,
    pub(super) supports_window_gathering: bool,
    pub(super) window_gathering_note: Option<&'static str>,
}

pub(super) fn parse_resolution_dims(value: &str) -> Option<(u32, u32)> {
    let (w, h) = value.split_once('x')?;
    Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))
}

pub(super) fn is_sentinel_resolution(resolution: &str) -> bool {
    let trimmed = resolution.trim();
    trimmed.eq_ignore_ascii_case("match_client") || trimmed.eq_ignore_ascii_case("match_host")
}

pub(super) fn resolve_display_capabilities(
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
    let current_res = current_resolution.trim();
    if !current_res.is_empty()
        && !is_sentinel_resolution(current_res)
        && !resolutions.iter().any(|r| r == current_res)
    {
        resolutions.push(current_res.to_string());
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
pub(super) struct SshInputChannel(pub(super) tokio_mpsc::UnboundedSender<Vec<u8>>);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_display_capabilities_excludes_sentinel_resolutions() {
        for sentinel in ["match_client", "match_host", "MATCH_CLIENT", "MATCH_HOST"] {
            let caps = resolve_display_capabilities(&[], None, false, sentinel, 60, 0);
            assert!(
                !caps
                    .resolutions
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case("match_client")
                        || r.eq_ignore_ascii_case("match_host")),
                "sentinel {sentinel} should not appear in display_caps.resolutions: {:?}",
                caps.resolutions
            );
        }

        let custom = resolve_display_capabilities(&[], None, false, "2880x1800", 60, 0);
        assert_eq!(
            custom.resolutions.iter().filter(|r| r.as_str() == "2880x1800").count(),
            1
        );

        let existing = resolve_display_capabilities(&[], None, false, "1920x1080", 60, 0);
        assert_eq!(
            existing.resolutions.iter().filter(|r| r.as_str() == "1920x1080").count(),
            1
        );
    }
}

