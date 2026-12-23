//! Pure-Rust Win32 Display Topology, Window Placement, and Desktop Recovery.
//!
//! Uses direct Win32 GDI / User32 calls (`EnumDisplayDevicesW`, `EnumDisplaySettingsW`,
//! `ChangeDisplaySettingsExW`, `EnumWindows`, `GetWindowPlacement`, `SetWindowPlacement`,
//! `GetWindowRect`, `SetWindowPos` with async flags and PID/TID/class identity checks).




mod mode_ops;
mod recovery;
mod selection;
mod super_screen;
mod types;
#[cfg(windows)]
pub(crate) mod win32_dc;

#[cfg(test)]
mod tests;

pub use mode_ops::{
    capture_desktop_mode, get_display_scale, resize_display_mode, resize_display_mode_ephemeral,
    set_display_scale,
};
#[allow(unused_imports)]
pub(crate) use recovery::{
    detect_active_virtual_display, expected_restore_monitor_paths,
    has_unexpected_new_physical_monitor, should_run_late_settle_pass,
    should_teardown_vdd_on_journal_restore,
};
pub use recovery::{
    capture_physical_monitor_modes, capture_window_placements, compute_dpi_scale_info,
    ensure_physical_display_not_undersized, gather_windows_to_primary, mode_already_matches,
    output_key, plan_undersized_physical_display_mode, restore_from_journal_entry,
    restore_primary_scales_and_windows, restore_primary_scales_and_windows_verified,
    select_closest_refresh_mode, JournalRestoreOutcome,
};
pub use selection::{
    activate_exclusive_display, activate_physical_displays_keeping_virtual,
    activate_physical_displays_keeping_virtual_with_primary,
    activate_virtual_display_keeping_physical,
    activate_virtual_display_keeping_physical_with_primary, active_monitor_friendly_names,
    active_session_output_keys, apply_display_selection, disable_display,
    disable_other_virtual_displays_after_exclusive_focus, has_available_mttvdd_target,
    has_available_virtual_target, has_known_physical_display, other_active_virtual_displays,
    plan_disable_display, restore_available_physical_displays,
    restore_available_physical_displays_with_primary,
    restore_expected_physical_displays_with_primary, select_physical_target,
    should_disable_other_virtual_display, validate_selection_request,
    windows_name_for_monitor_path,
};
pub use super_screen::{
    enter_super_screen, enter_super_screen_with_preexisting, exit_super_screen,
    finalize_physical_return, prepare_physical_return, prepare_physical_return_ex,
    should_teardown_virtual_on_super_screen_exit, snapshot_physical_recovery_if_missing,
    snapshot_physical_recovery_if_missing_checked, PhysicalRecoverySnapshotOutcome,
    snapshot_super_screen_recovery_if_missing, teardown_virtual_display,
    teardown_virtual_display_with_primary,
};
pub use types::{
    DesktopModeSnapshot, DisplayScaleInfo, DisplaySelectionOutcome, DisplaySelectionRequest,
    SuperScreenOutcome, DPI_SCALE_PERCENTS, MANAGED_VIRTUAL_DISPLAY_ID,
};

#[cfg(windows)]
use mode_ops::{
    capture_windows_impl, gather_windows_impl, restore_physical_primary_impl, restore_windows_impl,
    set_primary_by_windows_name_impl,
};
use recovery::disable_mttvdd_cleanly;
#[cfg(windows)]
use recovery::restore_saved_monitor_modes_impl;
