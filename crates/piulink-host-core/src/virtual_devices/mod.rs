//! Pure-Rust Windows virtual display (MttVDD / Indirect Display), virtual microphone
//! (PiuLinkMic / VB-Cable), virtual speaker detection (PowerShell-free Win32 registry probe),
//! and MSI / setup-audio custom action state handlers.

mod manager;
mod mic_install;
#[cfg(windows)]
mod mic_setup;
mod probe;
mod vdd;
mod vdd_settings;
#[cfg(windows)]
mod vdd_setup;

pub use manager::{
    classify_device_name, MsiDeviceAction, SavedAudioSnapshot, SetupAudioAction,
    VirtualDeviceInstallState, VirtualDeviceManager, VirtualDeviceStatus,
};
pub use mic_install::install_virtual_microphone_guided;
pub use probe::vigembus_installed;
pub use vdd::{
    inspect_vdd, install_vdd_from_winget, is_allowed_vdd_instance_id, is_vdd_enabled,
    is_vdd_installed, set_vdd_enabled, set_vdd_enabled_elevated, VddDeviceInfo,
};
pub(crate) use vdd::run_elevated_executable;
pub use vdd_settings::{
    create_vdd_output, ensure_vdd_curated_settings, ensure_vdd_custom_mode,
    ensure_vdd_resolution_in_xml, get_vdd_monitor_count, get_vdd_settings_dir,
    inject_vdd_dynamic_custom_mode, inject_vdd_dynamic_custom_mode_in_xml,
    parse_vdd_monitor_count, provision_vdd_settings_from_dir, refresh_and_verify_vdd_mode,
    refresh_and_verify_vdd_mode_with, refresh_vdd_display_modes, send_vdd_pipe_command,
    set_vdd_monitor_count, supported_refresh_rates_for_resolution, verify_vdd_mode_in_xml,
    VddModeRefreshStatus, MAX_DYNAMIC_CUSTOM_MODES,
};

#[cfg(test)]
mod tests;
