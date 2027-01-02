mod access;
mod authorized_devices;
mod chrome;
mod connection_history;
mod decode_probe_cache;
mod dialog;
mod dialog_access;
mod dialog_paint;
mod dialog_window;
mod dialog_template;
mod host_bridge;
mod host_config;
mod local_direct;
mod logs;
mod profile;
mod qos_probe;
mod routes;
mod skill_export;
mod ssh;
mod system;
mod theme;
mod update;

use self::chrome::*;
use self::dialog::Dialog;
use self::dialog_window::open_panel;
use self::system::wide;
use crate::window_style::Bounds;

pub(crate) use connection_history::{choose_connection_history, Selection as HistorySelection};
pub(crate) use decode_probe_cache::{
    format_auto_decode_hint, load_cached_report as load_decode_probe_cache,
};
pub(crate) use dialog_window::{open, open_local_access};
pub(crate) use host_bridge::{
    approve_local_request, change_authorized_device, disable_local_invite, enable_local_invite,
    list_authorized_devices, local_host_installed, local_host_languages,
    query_local_access_summary, reject_local_request, reveal_local_password, rotate_local_invite,
    rotate_local_temp_password, set_local_temp_password, set_local_temp_password_rotation,
    run_local_host_action, set_local_file_inbox, set_local_host_language, set_local_host_port, set_local_host_pref,
    set_local_password, set_local_public, set_local_rendezvous_servers, AuthorizedDeviceChange,
    AuthorizedDeviceSummary, HostLanguagesState, LocalHostPoll,
    LocalHostSummary,
};
#[cfg(test)]
pub(crate) use host_bridge::HostLanguageOption;
pub(crate) use host_config::{
    check_for_update, clear_logs, diagnostic_env_summary, diagnostic_events_json,
    installed_version_label, load_host_engine_config,
    load_local_file_inbox, load_logs, log_directory, prepare_update, preview_diagnostics_json, record_event,
    record_event_detail, save_host_engine_config,
    save_local_file_inbox, upload_diagnostics, upload_diagnostics_cli, HostEngineConfig, PreparedUpdate, UpdateRelease,
};
pub(crate) use local_direct::ensure_client_autostart_on_launch;
pub(crate) use profile::edit_profile;
pub(crate) use qos_probe::{quick_stun_udp_ping, run_udp_qos_probe, run_udp_qos_probe_report};
pub(crate) use routes::edit_routes;
pub(crate) use skill_export::{export_skill_zip, pick_skill_save_path};
pub(crate) use ssh::open_device_ssh;
pub(crate) use system::{
    load_cursor_scale_percent, save_cursor_scale_percent, save_matte_theme, system_prefers_dark,
    Appearance, Layout, MatteTheme,
};
pub(crate) use theme::{
    load_matte_reduced_motion, load_matte_theme, load_matte_transparent,
    save_matte_reduced_motion, save_matte_transparent,
};
pub(crate) const APPEARANCE_CHANGED: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 20;
pub(super) const OFFICIAL_RENDEZVOUS_HOST: &str = "piulink.atipiu.org";
pub(super) const OFFICIAL_RENDEZVOUS_AUTHORITY: &str = "piulink.atipiu.org:8443";
#[cfg(test)]
pub(super) const OFFICIAL_RENDEZVOUS_ORIGIN: &str = "https://piulink.atipiu.org:8443";
