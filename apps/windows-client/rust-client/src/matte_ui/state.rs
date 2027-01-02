use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};

use dioxus::prelude::*;
use tokio::sync::mpsc as tokio_mpsc;
use zeroize::{Zeroize, Zeroizing};
use uuid::Uuid;

use crate::commands::{
    Answer, Application, Device, Display, Prompt, Reply, StreamSettings,
};
use crate::devices::routes::{HistoryEntry, RouteInfo};
use crate::matte_theme::{MotionPreset, NavDirection};
use crate::settings::{self, AuthorizedDeviceSummary, LocalHostSummary, UpdateRelease};
use crate::ssh::{HostKeyPin, Profile as SshProfile};
use crate::stream::{ReconfigureControl, RecoveryPeer};

use super::modals_info::load_audio_exclude_processes;
use super::types::*;

pub(super) struct MatteUiState {
    pub(super) exe_path: PathBuf,
    pub(super) devices: Vec<Device>,
    pub(super) selected_id: String,
    pub(super) discovered: Vec<Device>,
    pub(super) apps: Vec<Application>,
    pub(super) app_host_id: Option<String>,
    pub(super) apps_request_target: Option<String>,
    pub(super) apps_target: Option<String>,
    pub(super) app_filter: AppFilter,
    pub(super) app_search: String,
    pub(super) apps_loading: bool,
    pub(super) displays: Vec<Display>,
    pub(super) displays_loading: bool,
    pub(super) displays_request_target: Option<String>,
    pub(super) host_displays: std::collections::HashMap<String, Vec<Display>>,
    pub(super) history_entries: Vec<HistoryEntry>,
    pub(super) device_routes: Vec<RouteInfo>,
    pub(super) device_routes_fixed: bool,
    pub(super) route_add_addr: String,
    pub(super) route_add_label: String,
    pub(super) route_rename_id: Option<Uuid>,
    pub(super) route_rename_label: String,

    // Connection & Stream
    pub(super) busy: bool,
    pub(super) connect_serial: u64,
    pub(super) connecting: bool,
    pub(super) progress: f64,
    pub(super) connection_text: String,
    pub(super) error: String,
    pub(super) active_cancel: Option<Arc<AtomicBool>>,
    pub(super) active_reconfigure: Option<Arc<ReconfigureControl>>,
    pub(super) active_stream: Option<Arc<AtomicBool>>,
    pub(super) active_stream_dest: Option<ActiveStreamTarget>,
    pub(super) live_streams: Vec<ConcurrentStream>,
    pub(super) pending_reconfigure: Option<PendingReconfigure>,
    pub(super) pending_prompt: Option<PendingPrompt>,
    pub(super) route_op_busy: bool,
    pub(super) route_op_serial: u64,
    pub(super) route_op_cancel: Option<Arc<AtomicBool>>,

    // Home Hero 9-digit remote control inputs
    pub(super) hero_code_input: String,
    pub(super) hero_pwd_input: String,
    pub(super) hero_pwd_visible: bool,
    pub(super) hero_remember_password: bool,
    pub(super) hero_history_open: bool,
    pub(super) remote_code_history: Vec<RemoteCodeHistoryItem>,
    pub(super) hero_auto_connect_after_save: bool,
    pub(super) hero_pending_password: Option<Zeroizing<String>>,
    pub(super) hero_pending_target: Option<String>,
    pub(super) pending_remember_password: Option<(String, Zeroizing<String>)>,
    pub(super) auto_tried_remembered_serial: Option<u64>,
    pub(super) host_temp_pwd_editing: bool,
    pub(super) host_temp_pwd_draft: String,
    pub(super) host_temp_pwd_custom_minutes_draft: String,

    // Add / Edit inputs
    pub(super) new_conn_tab: NewConnTab,
    pub(super) new_invite_input: String,
    pub(super) new_manual_port: String,
    pub(super) new_advanced_open: bool,
    pub(super) new_name_input: String,
    pub(super) new_addr_input: String,
    pub(super) new_addr_error: String,
    pub(super) invite_copied: bool,
    pub(super) edit_name_input: String,
    pub(super) edit_addr_input: String,
    pub(super) edit_unlock_input: String,
    pub(super) edit_error: String,

    // Modal, Navigation Motion & Menu
    pub(super) modal: ModalKind,
    pub(super) nav_dir: NavDirection,
    pub(super) view_transition_gen: u64,
    pub(super) tab_transition_gen: u64,
    pub(super) menu_open: bool,
    pub(super) settings_menu_open: bool,
    pub(super) menu_pos: (f64, f64),

    // Local Host
    pub(super) local_host: LocalHostSummary,
    pub(super) local_host_gen: u64,
    pub(super) local_host_gen_atomic: Arc<AtomicU64>,
    pub(super) local_host_busy: bool,
    pub(super) local_host_error: String,
    pub(super) host_encoder_mode: String,
    pub(super) local_host_prev_enabled: Option<bool>,
    pub(super) public_toggle_rev: u64,
    pub(super) host_new_pwd_input: String,
    pub(super) host_pwd_error: String,
    pub(super) host_pwd_confirm_disconnect: bool,
    pub(super) host_port_custom_enabled: bool,
    pub(super) host_port_toggle_rev: u64,
    pub(super) host_port_input: String,
    pub(super) host_port_dirty: bool,
    pub(super) host_port_error: String,
    pub(super) host_action_pwd_input: String,
    pub(super) trust_pwd_target_fp: Option<String>,
    pub(super) auth_devices: Vec<AuthorizedDeviceSummary>,
    pub(super) auth_devices_loading: bool,
    pub(super) auth_devices_error: String,

    // File Transfer & Receiver
    pub(super) transfers: Vec<TransferItem>,
    pub(super) transfer_serial: u64,
    pub(super) file_picker_busy: bool,
    pub(super) qr_import_busy: bool,
    pub(super) receiver: Option<ActiveFileReceiver>,
    pub(super) receiver_request: Option<Arc<AtomicBool>>,
    pub(super) receiver_port: Option<u16>,
    pub(super) receiver_device: String,
    pub(super) remote_files_target: String,
    pub(super) remote_files_roots: Vec<crate::native_files::RemoteRootEntry>,
    pub(super) remote_files_listing: Option<crate::native_files::RemoteDirectoryListing>,
    pub(super) remote_files_loading: bool,
    pub(super) remote_files_error: String,
    pub(super) remote_files_serial: u64,

    // SSH
    pub(super) ssh_device: String,
    pub(super) ssh_serial: u64,
    pub(super) ssh_host: String,
    pub(super) ssh_port: String,
    pub(super) ssh_user: String,
    pub(super) ssh_connected: bool,
    pub(super) ssh_connecting: bool,
    pub(super) ssh_status: String,
    pub(super) ssh_lines: Vec<String>,
    pub(super) ssh_cmd: String,
    pub(super) ssh_pending_trust: Option<(SshProfile, HostKeyPin)>,
    pub(super) ssh_pending_forget: Option<(SshProfile, HostKeyPin)>,
    pub(super) ssh_input_tx: Option<SshInputChannel>,
    pub(super) ssh_cancel: Option<Arc<AtomicBool>>,

    // Settings
    pub(super) settings_scope: SettingsScope,
    pub(super) settings_tab: SettingsTab,
    pub(super) host_tab: HostSettingsTab,
    pub(super) host_languages: settings::HostLanguagesState,
    pub(super) host_audio_exclude_input: String,
    pub(super) host_engine_cfg: settings::HostEngineConfig,
    pub(super) host_engine_fec_input: String,
    pub(super) host_engine_ping_input: String,
    pub(super) host_engine_error: String,
    pub(super) host_file_inbox_input: String,
    pub(super) host_file_inbox_dirty: bool,
    pub(super) host_file_inbox_error: String,
    pub(super) draft_settings: StreamSettings,
    pub(super) draft_display: Option<String>,
    pub(super) draft_dirty: bool,
    pub(super) draft_scope_device_id: Option<String>,
    pub(super) settings_use_global_default: bool,
    pub(super) advanced_network_open: bool,
    pub(super) device_online: std::collections::HashMap<String, bool>,
    pub(super) privacy_target: Option<String>,
    pub(super) host_codec_modes: std::collections::HashMap<String, u32>,
    pub(super) host_gamepad_modes: std::collections::HashMap<String, Vec<&'static str>>,
    pub(super) custom_port_enabled: bool,
    pub(super) custom_port_input: String,
    pub(super) custom_port_error: String,
    pub(super) rendezvous_servers_input: String,
    pub(super) rendezvous_servers_feedback: String,
    pub(super) rendezvous_servers_error: String,
    pub(super) matte_theme: settings::MatteTheme,
    pub(super) transparent: bool,
    pub(super) reduced_motion: bool,
    pub(super) logs_text: String,
    pub(super) logs_loading: bool,
    pub(super) logs_generation: u64,
    pub(super) logs_has_real_content: bool,
    pub(super) qos_probe_busy: bool,
    pub(super) qos_probe_text: String,
    pub(super) diag_desc: String,
    pub(super) diag_busy: bool,
    pub(super) diag_result: String,
    pub(super) diag_confirm_open: bool,
    pub(super) diag_preview: String,
    pub(super) skill_export_busy: bool,
    pub(super) update_busy: bool,
    pub(super) update_status: String,
    pub(super) update_status_is_error: bool,
    pub(super) update_release: Option<UpdateRelease>,
    pub(super) prepared_update: Option<settings::PreparedUpdate>,
    pub(super) skipped_update_version: String,
    pub(super) announcements: Vec<piulink_tunnel::updates::AnnouncementItem>,
    pub(super) dismissed_announcement_ids: Vec<String>,

    // Toast
    pub(super) toast: String,
    pub(super) toast_visible: bool,
    pub(super) toast_serial: u64,

    // Local AI Assist Drawer
    pub(super) ai_drawer_open: bool,
    pub(super) ai_authorized: bool,
    pub(super) ai_probing: bool,
    pub(super) ai_cc_switch_detected: bool,
    pub(super) ai_backends: Vec<crate::ai_assist::AiBackendInfo>,
    pub(super) ai_selected_backend_id: String,
    pub(super) ai_messages: Vec<crate::ai_assist::AssistMessage>,
    pub(super) ai_input: String,
    pub(super) ai_busy: bool,
    pub(super) ai_serial: u64,
    pub(super) ai_quick_replies: Vec<String>,
    pub(super) ai_next_msg_id: u64,

    // Event bus
    pub(super) tx: tokio_mpsc::UnboundedSender<UiEvent>,
}

pub(super) fn should_prompt_update(latest: &str, skipped: &str) -> bool {
    let latest = latest.trim();
    !latest.is_empty() && !latest.eq_ignore_ascii_case(skipped.trim())
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
pub(super) struct NoticesPrefs {
    #[serde(default)]
    pub(super) skipped_update_version: String,
    #[serde(default)]
    pub(super) dismissed_announcement_ids: Vec<String>,
}

fn notices_prefs_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("PiuLink").join("notices-state.json"))
}

pub(super) fn load_notices_prefs() -> NoticesPrefs {
    let Some(path) = notices_prefs_path() else {
        return NoticesPrefs::default();
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub(super) fn atomic_write_file(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    let parent = path
        .parent()
        .ok_or_else(|| "无法定位目标配置目录".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let tmp = parent.join(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.to_string());
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let src_w: Vec<u16> = tmp
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dst_w: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let ok = unsafe {
            MoveFileExW(
                src_w.as_ptr(),
                dst_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            let _ = std::fs::remove_file(&tmp);
            return Err(err.to_string());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        if let Err(err) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.to_string());
        }
        Ok(())
    }
}

pub(super) fn save_notices_prefs(prefs: &NoticesPrefs) {
    let Some(path) = notices_prefs_path() else {
        return;
    };
    if let Ok(json) = serde_json::to_string_pretty(prefs) {
        let _ = atomic_write_file(&path, json.as_bytes());
    }
}

pub(super) const MAX_REMOTE_CODE_HISTORY: usize = 20;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RemoteCodeHistoryItem {
    pub(super) target: String,
    #[serde(default = "default_history_kind")]
    pub(super) kind: String,
    #[serde(default)]
    pub(super) label: String,
    #[serde(default)]
    pub(super) last_used_ms: u64,
}

fn default_history_kind() -> String {
    "remote_code".to_string()
}

fn remote_code_history_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|dir| PathBuf::from(dir).join("PiuLink").join("remote-code-history.json"))
}

pub(super) fn load_remote_code_history() -> Vec<RemoteCodeHistoryItem> {
    let Some(path) = remote_code_history_path() else {
        return Vec::new();
    };
    let mut items: Vec<RemoteCodeHistoryItem> = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    items.retain(|i| !i.target.trim().is_empty());
    items.truncate(MAX_REMOTE_CODE_HISTORY);
    items
}

pub(super) fn save_remote_code_history(items: &[RemoteCodeHistoryItem]) {
    let Some(path) = remote_code_history_path() else {
        return;
    };
    if let Ok(json) = serde_json::to_string_pretty(items) {
        let _ = atomic_write_file(&path, json.as_bytes());
    }
}

pub(super) fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(super) fn format_history_target(item: &RemoteCodeHistoryItem) -> String {
    if item.kind == "remote_code" {
        if let Some(code) = piulink_tunnel::mobile_compat::normalize_remote_code(&item.target) {
            return piulink_tunnel::mobile_compat::format_remote_code(&code);
        }
    }
    item.target.clone()
}

pub(super) fn history_kind_badge(kind: &str) -> &'static str {
    match kind {
        "remote_code" => "9位远控码",
        "invite" => "邀请链接",
        _ => "直连地址",
    }
}

pub(super) fn format_history_relative_time(last_used_ms: u64) -> String {
    if last_used_ms == 0 {
        return String::new();
    }
    let now = now_epoch_ms();
    if now <= last_used_ms {
        return "刚刚".to_string();
    }
    let diff_secs = (now - last_used_ms) / 1000;
    if diff_secs < 60 {
        "刚刚".to_string()
    } else if diff_secs < 3600 {
        format!("{} 分钟前", diff_secs / 60)
    } else if diff_secs < 86_400 {
        format!("{} 小时前", diff_secs / 3600)
    } else {
        format!("{} 天前", diff_secs / 86_400)
    }
}

pub(super) fn record_remote_code_history_in_state(
    state: &mut MatteUiState,
    target: String,
    kind: String,
    label: String,
) {
    let trimmed = target.trim().to_string();
    if trimmed.is_empty() {
        return;
    }
    let norm_key = trimmed.to_lowercase();
    let existing_label = state
        .remote_code_history
        .iter()
        .find(|item| item.target.trim().to_lowercase() == norm_key)
        .map(|item| item.label.clone())
        .unwrap_or_default();
    state
        .remote_code_history
        .retain(|item| item.target.trim().to_lowercase() != norm_key);
    let effective_label = if !label.trim().is_empty() {
        label.trim().to_string()
    } else {
        existing_label
    };
    state.remote_code_history.insert(
        0,
        RemoteCodeHistoryItem {
            target: trimmed,
            kind,
            label: effective_label,
            last_used_ms: now_epoch_ms(),
        },
    );
    state.remote_code_history.truncate(MAX_REMOTE_CODE_HISTORY);
    save_remote_code_history(&state.remote_code_history);
}

pub(super) fn remove_remote_code_history_in_state(state: &mut MatteUiState, target: &str) {
    let norm_key = target.trim().to_lowercase();
    state
        .remote_code_history
        .retain(|item| item.target.trim().to_lowercase() != norm_key);
    save_remote_code_history(&state.remote_code_history);
}

pub(super) fn clear_remote_code_history_in_state(state: &mut MatteUiState) {
    state.remote_code_history.clear();
    save_remote_code_history(&state.remote_code_history);
}

impl MatteUiState {
    pub(super) fn new(exe_path: PathBuf, tx: tokio_mpsc::UnboundedSender<UiEvent>, open_host_on_start: bool) -> Self {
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
            route_rename_label: String::new(),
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
            hero_code_input: String::new(),
            hero_pwd_input: String::new(),
            hero_pwd_visible: false,
            hero_remember_password: false,
            hero_history_open: false,
            remote_code_history: load_remote_code_history(),
            hero_auto_connect_after_save: false,
            hero_pending_password: None,
            hero_pending_target: None,
            pending_remember_password: None,
            auto_tried_remembered_serial: None,
            host_temp_pwd_editing: false,
            host_temp_pwd_draft: String::new(),
            host_temp_pwd_custom_minutes_draft: "30".to_string(),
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
            host_encoder_mode: "auto".to_string(),
            local_host_prev_enabled: None,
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
            remote_files_target: String::new(),
            remote_files_roots: Vec::new(),
            remote_files_listing: None,
            remote_files_loading: false,
            remote_files_error: String::new(),
            remote_files_serial: 0,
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
            ssh_pending_forget: None,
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
            draft_dirty: false,
            draft_scope_device_id: None,
            settings_use_global_default: false,
            advanced_network_open: false,
            device_online: std::collections::HashMap::new(),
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
            transparent: settings::load_matte_transparent(),
            reduced_motion: settings::load_matte_reduced_motion(),
            logs_text: String::new(),
            logs_loading: false,
            logs_generation: 0,
            logs_has_real_content: false,
            qos_probe_busy: false,
            qos_probe_text: "未探测（点击「QoS 探测」按需检测，平时零负载）".to_string(),
            diag_desc: String::new(),
            diag_busy: false,
            diag_result: String::new(),
            diag_confirm_open: false,
            diag_preview: String::new(),
            skill_export_busy: false,
            update_busy: false,
            update_status: String::new(),
            update_status_is_error: false,
            update_release: None,
            prepared_update: None,
            skipped_update_version: load_notices_prefs().skipped_update_version,
            announcements: Vec::new(),
            dismissed_announcement_ids: load_notices_prefs().dismissed_announcement_ids,
            toast: String::new(),
            toast_visible: false,
            toast_serial: 0,
            ai_drawer_open: false,
            ai_authorized: false,
            ai_probing: false,
            ai_cc_switch_detected: false,
            ai_backends: Vec::new(),
            ai_selected_backend_id: String::new(),
            ai_messages: Vec::new(),
            ai_input: String::new(),
            ai_busy: false,
            ai_serial: 0,
            ai_quick_replies: Vec::new(),
            ai_next_msg_id: 1,
            tx,
        }
    }

    pub(super) fn selected_device(&self) -> Option<&Device> {
        self.devices
            .iter()
            .find(|d| d.target() == self.selected_id)
            .or_else(|| self.devices.first())
    }

    pub(super) fn settings_target_device(&self) -> Option<&Device> {
        if self.settings_use_global_default {
            None
        } else {
            self.selected_device()
        }
    }

    pub(super) fn sync_draft_from_selected(&mut self) {
        self.sync_active_stream_displays();
        if let Some(d) = self.settings_target_device().cloned() {
            self.draft_scope_device_id = d.id.clone();
            self.draft_settings = d
                .stream_settings
                .unwrap_or_else(crate::devices::load_default_stream_settings);
            self.draft_display = d.display_id;
        } else {
            self.draft_scope_device_id = None;
            self.draft_settings = crate::devices::load_default_stream_settings();
            self.draft_display = None;
        }
        self.draft_dirty = false;
    }

    pub(super) fn sync_draft_if_clean_or_device_changed(&mut self) {
        let current_id = self.settings_target_device().and_then(|d| d.id.clone());
        if !self.draft_dirty || self.draft_scope_device_id != current_id {
            self.sync_draft_from_selected();
        }
    }

    pub(super) fn pending_for_current_work(&self, serial: u64, prompt: Prompt, tx: std_mpsc::Sender<Answer>) -> Option<PendingPrompt> {
        let remember_password = crate::devices::password_store::PasswordStore::local()
            .ok()
            .is_some_and(|store| store.has(&prompt.host));
        let mut pending = PendingPrompt {
            serial,
            prompt,
            reply: Some(tx),
            password_input: Zeroizing::default(),
            remember_password,
        };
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

    pub(super) fn disconnect_ssh(&mut self) {
        self.ssh_serial = self.ssh_serial.wrapping_add(1);
        if let Some(cancel) = self.ssh_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.ssh_input_tx = None;
        self.ssh_pending_trust = None;
        self.ssh_pending_forget = None;
        self.ssh_connected = false;
        self.ssh_connecting = false;
    }

    pub(super) fn modal_depth(modal: &ModalKind) -> u8 {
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
            | ModalKind::SelfStreamConfirm { .. }
            | ModalKind::AuthPrompt
            | ModalKind::DeviceRoutes
            | ModalKind::HistoryRoutes { .. } => 2,
        }
    }

    pub(super) fn is_page_modal(modal: &ModalKind) -> bool {
        matches!(
            modal,
            ModalKind::Settings
                | ModalKind::Apps
                | ModalKind::Displays
                | ModalKind::Ssh
                | ModalKind::Transfer
        )
    }

    pub(super) fn cancel_route_op(&mut self) {
        self.route_op_serial = self.route_op_serial.wrapping_add(1);
        if let Some(cancel) = self.route_op_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.route_op_busy = false;
    }

    pub(super) fn revert_host_port_controls(&mut self) {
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

    pub(super) fn navigate_to_modal(&mut self, next: ModalKind) {
        self.menu_open = false;
        self.settings_menu_open = false;
        if self.modal == next {
            return;
        }
        if self.modal == ModalKind::Ssh {
            self.disconnect_ssh();
        }
        if next == ModalKind::NewConnection && self.modal != ModalKind::Discovered {
            self.new_invite_input.clear();
            self.new_addr_input.clear();
            self.new_manual_port.clear();
            self.new_name_input.clear();
            self.new_addr_error.clear();
            self.new_advanced_open = false;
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

    pub(super) fn navigate_back_home(&mut self) {
        self.navigate_to_modal(ModalKind::None);
    }

    pub(super) fn apply_apps_reply(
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

    pub(super) fn apps_modal_device(&self) -> Option<&Device> {
        if let Some(target) = self.apps_target.as_deref() {
            self.devices.iter().find(|d| d.target() == target)
        } else {
            self.selected_device()
        }
    }

    pub(super) fn apps_modal_target(&self) -> String {
        self.apps_target
            .clone()
            .or_else(|| self.selected_device().map(|d| d.target().to_owned()))
            .unwrap_or_default()
    }

    pub(super) fn set_settings_scope(&mut self, scope: SettingsScope) {
        if self.settings_scope != scope {
            self.nav_dir = match scope {
                SettingsScope::Host => NavDirection::Forward,
                SettingsScope::Client => NavDirection::Back,
            };
            self.settings_scope = scope;
            self.tab_transition_gen = self.tab_transition_gen.wrapping_add(1);
        }
    }

    pub(super) fn set_settings_tab(&mut self, tab: SettingsTab) {
        if self.settings_tab != tab {
            self.settings_tab = tab;
            self.tab_transition_gen = self.tab_transition_gen.wrapping_add(1);
        }
    }

    pub(super) fn set_host_tab(&mut self, tab: HostSettingsTab) {
        if self.host_tab != tab {
            self.host_tab = tab;
            self.tab_transition_gen = self.tab_transition_gen.wrapping_add(1);
        }
    }

    pub(super) fn set_new_conn_tab(&mut self, tab: NewConnTab) {
        if self.new_conn_tab != tab {
            self.new_conn_tab = tab;
            self.tab_transition_gen = self.tab_transition_gen.wrapping_add(1);
        }
    }

    pub(super) fn set_app_filter(&mut self, filter: AppFilter) {
        if self.app_filter != filter {
            self.app_filter = filter;
            self.tab_transition_gen = self.tab_transition_gen.wrapping_add(1);
        }
    }

    pub(super) fn root_classes(&self) -> String {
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

    pub(super) fn home_page_class(&self) -> &'static str {
        if self.modal == ModalKind::None
            && self.view_transition_gen > 0
            && self.nav_dir == NavDirection::Back
        {
            NavDirection::Back.page_class()
        } else {
            ""
        }
    }

    pub(super) fn active_modal_motion_class(&self) -> &'static str {
        if self.modal == ModalKind::None {
            ""
        } else if Self::is_page_modal(&self.modal) {
            self.nav_dir.page_class()
        } else {
            MotionPreset::Modal.class_name()
        }
    }

    pub(super) fn open_ssh_device(&mut self, target: &str) -> bool {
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

    pub(super) fn stop_receiver(&mut self) {
        if let Some(request) = self.receiver_request.take() {
            request.store(true, Ordering::Release);
        }
        self.receiver = None;
        self.receiver_port = None;
        self.receiver_device.clear();
    }

    pub(super) fn begin_receiver(&mut self, device_name: &str) -> Arc<AtomicBool> {
        self.stop_receiver();
        let request = Arc::new(AtomicBool::new(false));
        self.receiver_request = Some(Arc::clone(&request));
        self.receiver_device = device_name.to_owned();
        request
    }

    pub(super) fn is_current_receiver(&self, request: &Arc<AtomicBool>) -> bool {
        self.receiver_request.as_ref().is_some_and(|current| Arc::ptr_eq(current, request))
    }

    pub(super) fn prompt_password_key(&self, serial: u64, fallback: &str) -> String {
        self.live_streams.iter().find(|stream| stream.serial == serial)
            .map(|stream| stream.dest.target.clone())
            .unwrap_or_else(|| fallback.to_owned())
    }

    pub(super) fn live_stream_for_target(&self, target: &str) -> Option<&ConcurrentStream> {
        self.live_streams
            .iter()
            .rev()
            .find(|s| s.dest.target == target && s.running.load(Ordering::Acquire))
    }

    pub(super) fn stop_stream_for_target(&mut self, target: &str) -> bool {
        let mut stopped = false;
        for entry in &self.live_streams {
            if entry.dest.target == target && entry.running.load(Ordering::Acquire) {
                entry.cancel.store(true, Ordering::Release);
                stopped = true;
            }
        }
        stopped
    }

    pub(super) fn is_target_streaming(&self, target: &str) -> bool {
        self.live_stream_for_target(target).is_some()
            || (self
                .active_stream_dest
                .as_ref()
                .is_some_and(|dest| dest.target == target)
                && self.active_reconfigure.is_some())
    }

    pub(super) fn is_streaming_selected_device(&self) -> bool {
        let Some(selected) = self.selected_device().map(|d| d.target()) else {
            return false;
        };
        self.is_target_streaming(selected)
    }

    pub(super) fn is_active_stream_ready(&self) -> bool {
        if let Some(selected) = self.selected_device().map(|d| d.target()) {
            if let Some(entry) = self.live_stream_for_target(selected) {
                return entry.reconfigure.is_ready();
            }
        }
        self.active_reconfigure
            .as_ref()
            .is_some_and(|ctrl| ctrl.is_ready())
    }

    pub(super) fn can_reconfigure_active_stream(&self) -> bool {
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

    pub(super) fn sync_active_stream_displays(&mut self) -> bool {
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

    pub(super) fn displays_for_selected(&self) -> &[Display] {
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

    pub(super) fn displays_for_settings_target(&self) -> &[Display] {
        if self.settings_use_global_default {
            &[]
        } else {
            self.displays_for_selected()
        }
    }

    pub(super) fn begin_reconfigure_save(
        &mut self,
    ) -> Option<(String, StreamSettings, Option<String>, Arc<AtomicBool>)> {
        if self.settings_use_global_default || self.settings_target_device().is_none() {
            return None;
        }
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

    pub(super) fn finish_reconfigure_save(&mut self, result: Result<Reply, String>) -> String {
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

    pub(super) fn take_pending_reconfigure_restart(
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

    pub(super) fn clear_hero_connect_state(&mut self) {
        self.hero_auto_connect_after_save = false;
        self.hero_pending_target = None;
        if let Some(mut pwd) = self.hero_pending_password.take() {
            pwd.zeroize();
        }
        if let Some((_, mut pwd)) = self.pending_remember_password.take() {
            pwd.zeroize();
        }
    }

    pub(super) fn cancel_active_work(&mut self) {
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
        self.clear_hero_connect_state();
        self.connecting = false;
        self.busy = false;
        self.progress = 0.0;
        self.connection_text.clear();
        self.apps_loading = false;
        self.displays_loading = false;
        self.displays_request_target = None;
    }
}

